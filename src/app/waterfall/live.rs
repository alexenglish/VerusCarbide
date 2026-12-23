//! The dashboard owns chain discovery. Only blocks above the entry watermark
//! are considered. Resolve one block at a time so slow decoding cannot reorder it.
use super::*;

#[derive(Debug, Clone, Default)]
pub(super) struct Live {
    pub height: Option<u64>,
    pending: VecDeque<(BlockHash, Instant)>,
    request: Option<Arc<()>>,
    pub last_block: Option<Instant>,
    pub fallbacks: usize,
    pub incomplete: usize,
}

impl View {
    pub(in crate::app) fn observe(&mut self, snapshot: &DashboardSnapshot) {
        let Some(tip) = snapshot.tip.height else {
            return;
        };
        let Some(previous) = self.live.height.replace(tip) else {
            return;
        };
        self.live.height = Some(previous.max(tip));
        if tip <= previous {
            return;
        }
        let mut fresh = snapshot
            .blocks
            .iter()
            .filter(|b| b.summary.height > previous && b.summary.height <= tip)
            .collect::<Vec<_>>();
        fresh.sort_by_key(|b| b.summary.height);
        let now = Instant::now();
        self.live.last_block = Some(now);
        self.live
            .pending
            .extend(fresh.into_iter().map(|b| (b.summary.hash.clone(), now)));
    }
    fn admit(&mut self, store: &ObjectStore) {
        let Some((hash, at)) = self.live.pending.pop_front() else {
            return;
        };
        let Some(block) = store.block(&hash) else {
            return;
        };
        let production = block.summary.production_kind();
        for item in &block.summary.tx {
            if self.ids.contains(&item.txid) {
                continue;
            }
            let tx = best(item, store);
            if tx.raw.is_some() {
                let objects = super::classify::objects(tx, production, store);
                self.enqueue(item.txid.clone(), at, objects);
            }
        }
    }
}

fn best<'a>(item: &'a TransactionSummary, store: &'a ObjectStore) -> &'a TransactionSummary {
    store
        .transaction(&item.txid)
        .filter(|t| {
            t.summary.raw.is_some() && (item.raw.is_none() || t.raw_json["decodedBy"] != "ZMQ")
        })
        .map_or(item, |t| &t.summary)
}

fn needs_details(tx: &TransactionSummary) -> bool {
    let Some(raw) = &tx.raw else { return true };
    !raw["vout"].is_array()
        || raw["decodedBy"] == "ZMQ"
            && raw["vout"].as_array().is_some_and(|outputs| {
                outputs
                    .iter()
                    .any(|o| o["scriptPubKey"]["type"] == "nonstandard")
            })
}

pub(in crate::app) fn drive(state: &mut AppState, config: &Config, tx: &UnboundedSender<AppEvent>) {
    let Screen::Waterfall(view) = &mut state.screen else {
        return;
    };
    if view.live.request.is_some() {
        return;
    }
    let Some((hash, _)) = view.live.pending.front() else {
        return;
    };
    let Some(block) = state.store.block(hash) else {
        view.live.pending.pop_front();
        return;
    };
    if !config.daemon.control.polling()
        || !block
            .summary
            .tx
            .iter()
            .any(|t| needs_details(best(t, &state.store)))
    {
        view.admit(&state.store);
        return;
    }
    let request = Arc::new(());
    view.live.request = Some(request.clone());
    view.live.fallbacks += 1;
    let hash = hash.clone();
    let tx = tx.clone();
    let mut config = config.noninteractive();
    config.daemon.api_pool = Arc::default();
    let control = config.daemon.control.clone();
    let generation = control.generation();
    tokio::spawn(async move {
        let block = tokio::time::timeout(Duration::from_secs(4), verbose(config, hash))
            .await
            .ok()
            .and_then(Result::ok);
        let _ = tx.send(AppEvent::WaterfallBlock {
            request,
            control,
            generation,
            block: block.map(Box::new),
        });
    });
}

async fn verbose(config: Config, hash: BlockHash) -> Result<BlockRecord> {
    let client = RpcClient::for_config(&config)?;
    let output = client.get_block(BlockId::Hash(hash.clone()), 2).await?;
    anyhow::ensure!(output.result.hash == hash, "unexpected block");
    tokio::task::spawn_blocking(move || {
        let summary = output.result;
        let raw_json = rpc_result_value(&output.response_json)?;
        Ok(BlockRecord {
            prepared_transactions: prepare_embedded_transactions(&summary),
            summary,
            raw_json,
            detail_loaded: false,
        })
    })
    .await?
}

pub(in crate::app) fn finish(
    state: &mut AppState,
    request: Arc<()>,
    block: Option<Box<BlockRecord>>,
) {
    let Screen::Waterfall(view) = &mut state.screen else {
        return;
    };
    if !view
        .live
        .request
        .as_ref()
        .is_some_and(|r| Arc::ptr_eq(r, &request))
    {
        return;
    }
    view.live.request = None;
    if let Some(block) = block
        && let Some((hash, _)) = view.live.pending.front()
        && block.summary.hash == *hash
        && block.summary.tx.iter().all(|tx| !needs_details(tx))
        && let Some(original) = state.store.block(hash)
        && original.summary.height == block.summary.height
        && original
            .summary
            .tx
            .iter()
            .map(|t| &t.txid)
            .eq(block.summary.tx.iter().map(|t| &t.txid))
    {
        state.store.insert_block(*block);
    } else {
        view.live.incomplete += 1;
    }
    view.admit(&state.store);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{regression_config, regression_state};

    fn snapshot(height: u64, txs: &[(u64, &[&str])]) -> DashboardSnapshot {
        let blocks = txs
            .iter()
            .map(|(h, ids)| {
                let transactions = ids
                    .iter()
                    .map(|id| {
                        json!({
                            "txid":id, "vin":[{"coinbase":"01"}],
                            "vout":[{"valueSat":1,"scriptPubKey":{"type":"pubkeyhash"}}]
                        })
                    })
                    .collect::<Vec<_>>();
                let raw = json!({"height":h,"time":h,"hash":h.to_string(),
                "blocktype":"minted","tx":transactions});
                let summary = serde_json::from_value(raw.clone()).unwrap();
                BlockRecord {
                    prepared_transactions: prepare_embedded_transactions(&summary),
                    summary,
                    raw_json: raw,
                    detail_loaded: false,
                }
            })
            .collect();
        DashboardSnapshot {
            tip: ChainTipStatus {
                height: Some(height),
                ..regression_state().tip
            },
            blocks,
        }
    }
    #[test]
    fn waterfall_newest_first_dashboard_is_metered_oldest_first_without_replay() {
        let mut state = regression_state();
        let config = regression_config();
        let (tx, mut rx) = unbounded_channel();
        push_screen(&mut state, screen());
        let snapshot = snapshot(
            3,
            &[
                (3, &["third", "second"]),
                (2, &["first", "second"]),
                (1, &["old"]),
            ],
        );
        for _ in 0..2 {
            apply_app_event(&mut state, AppEvent::DashboardRefresh(Ok(snapshot.clone())));
            drive(&mut state, &config, &tx);
            drive(&mut state, &config, &tx);
        }
        let Screen::Waterfall(view) = &mut state.screen else {
            panic!()
        };
        assert!(rx.try_recv().is_err());
        assert_eq!(
            view.queue.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(),
            ["first", "second", "third"]
        );
        assert!(view.queue.iter().all(|b| b.objects[0].kind == Kind::Pos));
        assert_eq!(view.live.fallbacks, 0);
    }

    #[test]
    fn waterfall_stale_reply_after_reset_cannot_feed_the_new_chain() {
        let mut state = regression_state();
        state.screen = screen();
        apply_app_event(
            &mut state,
            AppEvent::DashboardRefresh(Ok(snapshot(5, &[(5, &["old"])]))),
        );
        let Screen::Waterfall(view) = &state.screen else {
            panic!()
        };
        assert!(view.live.pending.is_empty());
        apply_app_event(
            &mut state,
            AppEvent::DashboardRefresh(Ok(snapshot(6, &[(6, &["new"])]))),
        );
        let Screen::Waterfall(view) = &mut state.screen else {
            panic!()
        };
        let request = Arc::new(());
        view.live.request = Some(request.clone());
        finish(&mut state, Arc::new(()), None);
        let Screen::Waterfall(view) = &state.screen else {
            panic!()
        };
        assert!(view.queue.is_empty());
        assert_eq!(view.live.pending.len(), 1);
        finish(&mut state, request, None);
        let Screen::Waterfall(view) = &state.screen else {
            panic!()
        };
        assert_eq!(view.queue[0].id, "new");
        assert_eq!(view.live.incomplete, 1);
    }

    #[test]
    fn waterfall_requires_verbose_data_only_for_missing_or_undecoded_scripts() {
        let tx = |raw| TransactionSummary {
            txid: "a".repeat(64),
            raw,
        };
        assert!(needs_details(&tx(None)));
        assert!(needs_details(&tx(Some(json!({"txid":"a"})))));
        for (kind, expected) in [
            ("nonstandard", true),
            ("pubkeyhash", false),
            ("pubkey", false),
            ("nulldata", false),
        ] {
            let raw = json!({"decodedBy":"ZMQ","vout":[{"scriptPubKey":{"type":kind}}]});
            assert_eq!(needs_details(&tx(Some(raw))), expected);
        }
        assert!(!needs_details(&tx(Some(
            json!({"vout":[{"scriptPubKey":{"type":"cryptocondition","reservetransfer":{}}}]})
        ))));
    }
}
