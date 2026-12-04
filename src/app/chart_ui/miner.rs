use super::*;
use std::collections::{BTreeMap, BTreeSet};

// Address labels supplied in KnownPoolAddresses.sed.
const POOL_ADDRESSES: &[(&str, &str)] = &[
    ("RXTQnEiivwjvxwiwFDH39xX9yrf8VmPMmt", "011data"),
    ("RBMmSC4w1FUjLtEPNS7J2NfKj23xwNdZo3", "AiH"),
    ("RBBxnQZyPhAwcejNK25wdQEpp6JgTkfbww", "AOD-tech"),
    ("RQEFyoSmiYbdhCfR3o6G6PLoauRR6tU5cq", "ciscotech"),
    ("RYMPmGZEkX5TNcouypSXszM6CMRkLteKoo", "Community pool"),
    ("RQvauDKH4ivDY9uCMvv8LpfdVUw35roxyC", "daemoncoins"),
    ("RWyCyhLW4koEXs5ZaJabeBQ4LHuSYearod", "Luckpool"),
    ("R9ZBLh1nCyQKLn4EYLKzhAFowJDDhCZ9vM", "Popablock"),
    ("RPqYBReGEnPPRpVF9eJBNBvCDwv7XxQnyS", "Quickpool"),
    ("RDiZSEYuT8G5brv538He2mgFrjtCNMJ1CV", "Verus.farm"),
    ("RKNfKXfyffwngQZqJLYUsWJ8JMNb7FR7f1", "wattpool"),
    ("RLSed6KVEkT6nEoipn4NqKHzLupUXk9Rou", "Zergpool"),
    ("R9Q9v3i6TgtFjx33UKEmxUtS5m6ri6rZDw", "zpool"),
];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Payout {
    Destination(String),
    Pool(&'static str),
    MultiplePools,
    Split,
    Ambiguous,
    Unavailable,
}

impl Payout {
    fn label(&self) -> &str {
        match self {
            Self::Destination(address) => address,
            Self::Pool(name) => name,
            Self::MultiplePools => "Multiple known pool addresses",
            Self::Split => "Split payout",
            Self::Ambiguous => "Ambiguous payout",
            Self::Unavailable => "Coinbase unavailable",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct Distribution {
    counts: BTreeMap<Payout, usize>,
}

fn payout(coinbase: &Value) -> Payout {
    if !coinbase["vin"][0]["coinbase"].is_string() {
        return Payout::Unavailable;
    }
    let Some(outputs) = coinbase["vout"].as_array() else {
        return Payout::Unavailable;
    };
    let mut recipient = None;
    let mut split = false;
    let mut ambiguous = false;
    let mut pool_matches = BTreeSet::new();
    for output in outputs {
        let Some(amount) = output["value"].as_f64() else {
            return Payout::Unavailable;
        };
        if amount <= 0.0 {
            continue;
        }
        let script = &output["scriptPubKey"];
        if script["spendableoutput"].as_bool() != Some(false)
            && let Some(addresses) = script["addresses"].as_array()
        {
            for address in addresses.iter().filter_map(Value::as_str) {
                if let Some(&entry) = POOL_ADDRESSES.iter().find(|entry| entry.0 == address) {
                    pool_matches.insert(entry);
                }
            }
        }
        let standard = matches!(
            script["type"].as_str(),
            Some("pubkey" | "pubkeyhash" | "scripthash")
        );
        let simple_condition =
            script["evalnone"] == "valid" && script["reqSigs"].as_u64() == Some(1);
        let destination = script["addresses"]
            .as_array()
            .filter(|addresses| addresses.len() == 1 && (standard || simple_condition))
            .and_then(|addresses| addresses[0].as_str())
            .filter(|address| !address.is_empty());
        let Some(destination) = destination else {
            ambiguous = true;
            continue;
        };
        split |= recipient.is_some_and(|previous| previous != destination);
        recipient = Some(destination);
    }
    match pool_matches.len() {
        0 => {}
        1 => return Payout::Pool(pool_matches.first().unwrap().1),
        _ => return Payout::MultiplePools,
    }
    if ambiguous {
        return Payout::Ambiguous;
    }
    if split {
        return Payout::Split;
    }
    recipient.map_or(Payout::Ambiguous, |address| {
        Payout::Destination(address.into())
    })
}

pub(in crate::app) fn payout_label(coinbase: &Value) -> Option<String> {
    match payout(coinbase) {
        Payout::Destination(address) => Some(address),
        kind @ (Payout::Pool(_) | Payout::MultiplePools | Payout::Split | Payout::Ambiguous) => {
            Some(kind.label().into())
        }
        Payout::Unavailable => None,
    }
}

async fn coinbase_payout(
    client: &RpcClient,
    cache: &Cache,
    config: &Config,
    source: &str,
    height: u64,
    hash: &str,
) -> Result<Payout> {
    let block = fee_pool::read(
        client,
        cache,
        config,
        source,
        "getblock",
        &[json!(hash), json!(1)],
    )
    .await?;
    anyhow::ensure!(
        block["hash"].as_str() == Some(hash) && block["height"].as_u64() == Some(height)
    );
    let txid = block["tx"][0]
        .as_str()
        .filter(|id| valid_hash(id))
        .context("Coinbase reference unavailable")?;
    if let Ok(tx) = fee_pool::read(
        client,
        cache,
        config,
        source,
        "getrawtransaction",
        &[json!(txid), json!(1)],
    )
    .await
        && tx["txid"].as_str() == Some(txid)
        && tx["blockhash"].as_str() == Some(hash)
    {
        return Ok(payout(&tx));
    }
    // A daemon without a transaction index can still supply the coinbase by block.
    let full = fee_pool::read(
        client,
        cache,
        config,
        source,
        "getblock",
        &[json!(hash), json!(2)],
    )
    .await?;
    anyhow::ensure!(
        full["hash"].as_str() == Some(hash)
            && full["height"].as_u64() == Some(height)
            && full["tx"][0]["txid"].as_str() == Some(txid)
    );
    Ok(payout(&full["tx"][0]))
}

pub(super) async fn load(
    config: &Config,
    view: &View,
    page: &mut Page,
    tx: &UnboundedSender<AppEvent>,
) -> Result<()> {
    let client = RpcClient::for_config(config)?;
    let cache = Cache::open(&config.cache_path)?;
    let mut samples = page
        .samples
        .iter()
        .filter(|sample| sample.production == "work" && sample.height > 0);
    let mut published = Instant::now();
    loop {
        let mut batch = tokio::task::JoinSet::new();
        for sample in samples.by_ref().take(8) {
            let (height, hash) = (sample.height, sample.hash.clone());
            let (client, cache, config, source) = (
                client.clone(),
                cache.clone(),
                config.clone(),
                page.source.clone(),
            );
            batch.spawn(async move {
                coinbase_payout(&client, &cache, &config, &source, height, &hash)
                    .await
                    .unwrap_or(Payout::Unavailable)
            });
        }
        if batch.is_empty() {
            break;
        }
        while let Some(result) = batch.join_next().await {
            *page.miners.counts.entry(result?).or_default() += 1;
        }
        if published.elapsed() >= Duration::from_millis(250) {
            tx.send(AppEvent::ChartUpdated {
                request: view.request,
                page: Some(page.clone()),
                done: false,
                error: None,
            })?;
            published = Instant::now();
        }
    }
    Ok(())
}

fn ranked_payouts(page: &Page) -> Vec<(&Payout, &usize)> {
    let mut rows: Vec<_> = page.miners.counts.iter().collect();
    rows.sort_unstable_by(|(a, ac), (b, bc)| bc.cmp(ac).then_with(|| a.cmp(b)));
    rows
}

pub(super) fn selected_address(view: &View) -> Option<&str> {
    if view.miner_reference {
        return POOL_ADDRESSES
            .get(view.miner_reference_row)
            .map(|entry| entry.0);
    }
    let rows = ranked_payouts(view.page.as_ref()?);
    let (payout, _) = rows.get(view.miner_row.min(rows.len().saturating_sub(1)))?;
    match payout {
        Payout::Destination(address) => Some(address),
        Payout::Pool(name) => {
            let mut addresses = POOL_ADDRESSES.iter().filter(|entry| entry.1 == *name);
            let address = addresses.next()?.0;
            addresses.next().is_none().then_some(address)
        }
        _ => None,
    }
}

pub(super) fn last_row(view: &View) -> usize {
    if view.miner_reference {
        return POOL_ADDRESSES.len() - 1;
    }
    view.page
        .as_ref()
        .map_or(0, |page| page.miners.counts.len().saturating_sub(1))
}

pub(super) fn identity_references(view: &View) -> BTreeSet<String> {
    view.page
        .iter()
        .flat_map(|page| page.miners.counts.keys())
        .filter_map(|payout| match payout {
            Payout::Destination(address) if looks_like_identity_address(address) => {
                Some(address.clone())
            }
            _ => None,
        })
        .collect()
}

pub(super) fn render(
    frame: &mut Frame<'_>,
    theme: &Theme,
    view: &View,
    area: Rect,
    identity_display: impl Fn(&str) -> String,
) {
    if view.miner_reference {
        render_reference(frame, theme, view, area);
        return;
    }
    let [header, plot, endpoints] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(2),
    ])
    .areas(area);
    let border = plot_frame(theme);
    let [columns, body] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(border.inner(plot));
    frame.render_widget(border, plot);
    let Some(page) = &view.page else {
        frame.render_widget(
            Paragraph::new(view.error.as_deref().unwrap_or("Loading block headers…"))
                .style(theme.muted()),
            header,
        );
        return;
    };
    render_endpoints(frame, theme, page, endpoints);
    let rows = ranked_payouts(page);
    let checked: usize = rows.iter().map(|(_, count)| **count).sum();
    let mined = page
        .samples
        .iter()
        .filter(|sample| sample.production == "work" && sample.height > 0)
        .count();
    let unknown = page
        .samples
        .iter()
        .filter(|sample| sample.production == "unknown")
        .count();
    let status = view.error.as_deref().unwrap_or(&page.status);
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(format!("{checked}/{mined} PoW coinbases checked")),
            Line::from(format!(
                "{status} · {unknown} unknown block types · Genesis excluded"
            )),
            Line::from(if view.miner_table {
                "Tab chart · p pool addresses"
            } else {
                "Tab table · p pool addresses · Bars show share of PoW blocks"
            }),
        ])
        .style(theme.muted()),
        header,
    );
    let visible = usize::from(body.height);
    let content = scroll_view::content_area(body, rows.len() > visible);
    let label_width = usize::from(content.width).saturating_sub(20).clamp(1, 40);
    let heading = if view.miner_table {
        format!(
            "  {:label_width$} {:>7} {:>8}",
            "Payout destination", "Blocks", "Share"
        )
    } else {
        "  Payout destination".into()
    };
    frame.render_widget(Paragraph::new(heading).style(theme.focused()), columns);
    let selected = view.miner_row.min(rows.len().saturating_sub(1));
    let first = selected.saturating_add(1).saturating_sub(visible);
    let lines: Vec<_> = rows
        .iter()
        .enumerate()
        .skip(first)
        .take(visible)
        .map(|(index, (payout, count))| {
            let share = **count as f64 / mined.max(1) as f64;
            let cursor = if index == selected { "› " } else { "  " };
            let display = match payout {
                Payout::Destination(address) if looks_like_identity_address(address) => {
                    identity_display(address)
                }
                _ => payout.label().to_owned(),
            };
            let label: String = display.chars().take(label_width).collect();
            let selected = index == selected;
            let row_style = if selected {
                theme.selection_cursor()
            } else {
                theme.link()
            };
            if view.miner_table {
                return Line::styled(
                    format!(
                        "{cursor}{label:label_width$} {:>7} {:>7.1}%",
                        count,
                        share * 100.0
                    ),
                    row_style,
                );
            }

            let bar_width = usize::from(content.width).saturating_sub(label_width + 3);
            let length =
                ((share * bar_width as f64).round() as usize).max(usize::from(bar_width > 0));
            let bar = if selected {
                Span::styled(
                    "─".repeat(length),
                    Style::default().fg(theme.accent).bg(theme.link),
                )
            } else {
                Span::styled("█".repeat(length), theme.link())
            };
            Line::from(vec![
                Span::styled(format!("{cursor}{label:label_width$} "), row_style),
                bar,
            ])
        })
        .collect();
    if rows.is_empty() {
        let message = if view.loading {
            "Loading mining payouts…"
        } else {
            "No PoW coinbases in this range."
        };
        frame.render_widget(Paragraph::new(message).style(theme.muted()), content);
    } else {
        frame.render_widget(Paragraph::new(lines), content);
    }
    scroll_view::render(frame, theme, body, rows.len(), first, visible);
}

fn render_reference(frame: &mut Frame<'_>, theme: &Theme, view: &View, area: Rect) {
    let [heading, body] = Layout::vertical([Constraint::Length(3), Constraint::Min(0)]).areas(area);
    let text = Paragraph::new(vec![
        Line::styled("Known pool addresses", theme.focused()),
        Line::from("One listed address in a payout assigns the block to its pool."),
        Line::from("Enter opens address · p back to payouts"),
    ]);
    frame.render_widget(text, heading);
    let stacked = body.width < 60;
    let row_height = if stacked { 2 } else { 1 };
    let visible = usize::from(body.height) / row_height;
    let first = view
        .miner_reference_row
        .saturating_add(1)
        .saturating_sub(visible);
    let content = scroll_view::content_area(body, POOL_ADDRESSES.len() > visible);
    let mut lines = Vec::new();
    for (index, (address, name)) in POOL_ADDRESSES.iter().enumerate().skip(first).take(visible) {
        let selected = index == view.miner_reference_row;
        let mut row = vec![
            theme.selection_marker(selected),
            Span::raw(format!(" {name:16}")),
        ];
        let value = theme.value("pool address", *address, theme.link());
        if stacked {
            lines.push(Line::from(row));
            lines.push(Line::from(vec![Span::raw("  "), value]));
        } else {
            row.push(value);
            lines.push(Line::from(row));
        }
    }
    frame.render_widget(Paragraph::new(lines), content);
    scroll_view::render(frame, theme, body, POOL_ADDRESSES.len(), first, visible);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_only_unambiguous_positive_coinbase_outputs() {
        let reward = |address| {
            json!({
                "value": 1.0, "scriptPubKey": {"type": "pubkeyhash", "addresses": [address]}
            })
        };
        let mut coinbase = json!({
            "vin": [{"coinbase":"00"}],
            "vout": [reward("destination-a"), json!({"value":0}), reward("destination-a")]
        });
        assert_eq!(
            payout(&coinbase),
            Payout::Destination("destination-a".into())
        );
        coinbase["vout"][2] = reward("destination-b");
        assert_eq!(payout(&coinbase), Payout::Split);
        coinbase["vout"][1] = json!({"value":1, "scriptPubKey":{"type":"multisig"}});
        assert_eq!(payout(&coinbase), Payout::Ambiguous);
        coinbase["vin"] = json!([]);
        assert_eq!(payout(&coinbase), Payout::Unavailable);
    }

    #[test]
    fn attributes_only_one_distinct_known_pool_address() {
        let (first_address, first_name) = POOL_ADDRESSES[0];
        let (second_address, _) = POOL_ADDRESSES[1];
        let reward = |address: &str, value: u64| {
            json!({
                "value": value,
                "scriptPubKey": {"type": "pubkeyhash", "addresses": [address]}
            })
        };
        let mut coinbase = json!({
            "vin": [{"coinbase":"00"}],
            "vout": [
                reward(first_address, 1),
                reward("unlisted-destination", 1),
                reward(first_address, 1),
                reward(second_address, 0)
            ]
        });
        assert_eq!(payout(&coinbase), Payout::Pool(first_name));
        assert_eq!(payout_label(&coinbase).as_deref(), Some(first_name));
        coinbase["vout"][3]["value"] = json!(1);
        assert_eq!(payout(&coinbase), Payout::MultiplePools);
    }

    #[test]
    fn reads_verushash_version_from_pow_header() {
        let mut raw = json!({"blocktype":"mined", "version":4});
        assert_eq!(block_pow_hash(1, &raw), Some("VerusHash 1"));
        assert_eq!(block_pow_hash(0, &raw), Some("SHA-256d (genesis)"));
        raw["version"] = json!(65540);
        for (solution, expected) in [
            ("01000000", "VerusHash 2.0"),
            ("03000000", "VerusHash 2.1"),
            ("04000000", "VerusHash 2.2"),
            ("05000000", "VerusHash 2.2"),
            ("07000000", "VerusHash 2.2"),
            ("08000000", "VerusHash 2.2"),
            ("09000000", "VerusHash 2.3"),
        ] {
            raw["solution"] = json!(solution);
            assert_eq!(block_pow_hash(1, &raw), Some(expected));
        }
        raw["solution"] = json!("0300");
        assert_eq!(block_pow_hash(1, &raw), None);
        raw = json!({"flags":"proof-of-work", "version":4});
        assert_eq!(block_pow_hash(1, &raw), Some("VerusHash 1"));
        raw["validationtype"] = json!("stake");
        assert_eq!(block_pow_hash(1, &raw), None);
    }
}
