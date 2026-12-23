//! One formation per physical output. Transaction-level facts (for example
//! omitted reserve value) may also have no corresponding transparent output.
use super::*;
use crate::domain::{BlockProductionKind, FinalizationTag, IdentityOperation, MarketplaceTag};
use std::sync::LazyLock;

static VRSC: LazyLock<String> = LazyLock::new(|| {
    crate::world::system_id("VRSC", crate::world::Network::Mainnet)
        .expect("VRSC system")
        .to_string()
});

fn route(script: &Value, store: &ObjectStore, incoming: bool) -> Option<Kind> {
    let (data, peer) = if incoming {
        (&script["crosschainimport"], "sourcesystemid")
    } else {
        (&script["crosschainexport"], "destinationsystemid")
    };
    let system = data[peer].as_str()?;
    let local = store
        .workspace_system
        .as_ref()
        .map(AsRef::as_ref)
        .or(store.chain.chain_id.as_deref())?;
    if system == local {
        return Some(if incoming {
            Kind::LocalIn
        } else {
            Kind::LocalOut
        });
    }
    let gateway = system == notarization_ui::VETH_SYSTEM_ID
        || store.currencies_by_id.get(system).is_some_and(|record| {
            record.definition_json["options"]
                .as_u64()
                .is_some_and(|flags| flags & 0x80 != 0)
        });
    Some(match (gateway, incoming) {
        (true, true) => Kind::GatewayIn,
        (true, false) => Kind::GatewayOut,
        (false, true) => Kind::PbaasIn,
        (false, false) => Kind::PbaasOut,
    })
}

fn protocol(output: &Value, store: &ObjectStore) -> Option<Kind> {
    let script = &output["scriptPubKey"];
    let tags = output_tags(output);
    let has = |kind| tags.iter().any(|tag| tag.kind == kind);
    if has(OutputTagKind::Burn) {
        return Some(Kind::ReserveBurn);
    }
    if has(OutputTagKind::CurrencyDefinition) {
        let def = &script["currencydefinition"];
        let options = def["options"].as_u64().unwrap_or_default();
        return Some(if options & 0x100 != 0 {
            Kind::Chain
        } else if def["nativecurrencyid"].is_object() {
            Kind::Mapped
        } else if options & 0x800 != 0 {
            Kind::Tokenized
        } else {
            Kind::Currency
        });
    }
    if has(OutputTagKind::Import) {
        return route(script, store, true);
    }
    if has(OutputTagKind::Export) {
        return route(script, store, false);
    }
    if has(OutputTagKind::ReserveTransfer) {
        let transfer = &script["reservetransfer"];
        return Some(if transfer["refund"] == true {
            Kind::Refund
        } else if transfer["preconvert"] == true {
            Kind::Preconvert
        } else if has(OutputTagKind::Conversion) {
            let into = transfer["destinationcurrencyid"].as_str() == Some(VRSC.as_str());
            let from = transfer["currencyvalues"].get(VRSC.as_str()).is_some();
            match (into, from) {
                (true, false) => Kind::IntoVrsc,
                (false, true) => Kind::OutOfVrsc,
                _ => Kind::Neutral,
            }
        } else {
            Kind::ReservePayment
        });
    }
    if script["reservedeposit"].is_object() {
        return Some(Kind::Deposit);
    }
    tags.iter().find_map(|tag| match tag.kind {
        OutputTagKind::NotarizationFinalization(FinalizationTag::Pending) => Some(Kind::Pending),
        OutputTagKind::NotarizationFinalization(
            FinalizationTag::Confirms | FinalizationTag::ConfirmsEarlier,
        ) => Some(Kind::Confirmed),
        OutputTagKind::ExportFinalization(_) => Some(Kind::Finalization),
        OutputTagKind::NotaryEvidence => Some(Kind::Evidence),
        _ => None,
    })
}

fn refund_region(raw: &Value, outputs: &[Value]) -> Option<Range<usize>> {
    let (i, import) = outputs
        .iter()
        .enumerate()
        .find_map(|(i, o)| o["scriptPubKey"].get("crosschainimport").map(|v| (i, v)))?;
    let id = import["importcurrencyid"].as_str()?;
    let refunding = outputs.iter().any(|o| {
        ["acceptednotarization", "earnednotarization"]
            .iter()
            .any(|key| {
                let n = &o["scriptPubKey"][key];
                let state = &n["currencystate"];
                n["currencyid"] == id
                    && (state["refunding"] == true
                        || crate::currency_status::classify(state)
                            == crate::currency_status::LaunchStatus::Failed)
            })
    });
    if !refunding {
        return None;
    }
    let (start, region) = crate::defi::generated_region(raw, import, i as u32)?;
    Some(start..start + region.len())
}

pub(super) fn objects(
    tx: &TransactionSummary,
    production: BlockProductionKind,
    store: &ObjectStore,
) -> Vec<Object> {
    let Some(raw) = tx.raw.as_ref() else {
        return vec![];
    };
    let tags = transaction_tags(tx, store);
    let has = |t| tags.contains(&t);
    let source: Arc<str> = tx.txid.as_str().into();
    let mut result = Vec::new();
    let mut emit = |kind, output, bytes, text: Option<&str>| {
        let glyphs = text
            .filter(|s| !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_graphic()))
            .map_or_else(|| source.clone(), Arc::from);
        result.push(Object {
            kind,
            bytes,
            output,
            glyphs,
        });
    };
    for (kind, key, field, count) in [
        (
            Kind::ShieldIn,
            "vshieldedspend",
            "nullifier",
            private_input_count(raw),
        ),
        (
            Kind::ShieldOut,
            "vshieldedoutput",
            "cmu",
            private_output_count(raw),
        ),
    ] {
        let array = case_insensitive_field(raw, key);
        for i in 0..count {
            let text = array.and_then(|a| a.get(i)).and_then(|v| v[field].as_str());
            emit(kind, (kind == Kind::ShieldOut).then_some(i), 0, text);
        }
    }
    if has(TransactionTag::ConsumptionBurn) {
        emit(Kind::ConsumptionBurn, None, 0, None);
    }
    if has(TransactionTag::StakeGuardEnforcement) {
        emit(Kind::Cheat, None, 0, None);
    }
    let outputs = raw["vout"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let refunds = refund_region(raw, outputs);
    let identities = crate::domain::identity_operations(raw);
    for (i, out) in outputs.iter().enumerate() {
        let script = &out["scriptPubKey"];
        let payment = marketplace_trace::native_amount(out).is_some_and(|n| n > 0)
            || script["reserveoutput"].is_object();
        let kind = if i == 0 && has(TransactionTag::Marketplace(MarketplaceTag::Offer)) {
            Kind::Offer
        } else if i == 0 && has(TransactionTag::Marketplace(MarketplaceTag::OfferTaken)) {
            Kind::Execution
        } else if let Some(k) = protocol(out, store) {
            k
        } else if script.get("identityprimary").is_some() {
            match identities.get(&i) {
                Some(IdentityOperation::Registration) => Kind::Registration,
                Some(IdentityOperation::Update)
                    if store
                        .oracle
                        .as_ref()
                        .is_some_and(|oracle| oracle.identity(&script["identityprimary"])) =>
                {
                    Kind::Oracle
                }
                Some(IdentityOperation::Update) => Kind::Update,
                // The import already has its own formation.
                Some(IdentityOperation::Import) | None => continue,
            }
        } else if script["identityreservation"].is_object()
            || script["identityadvancedreservation"].is_object()
            || script["identityregistration"].is_object()
        {
            Kind::Reveal
        } else if script.get("commitmenthash").is_some() && has(TransactionTag::NameCommitment) {
            Kind::Commitment
        } else if !payment
            || script["type"] == "nulldata"
            || script["type"] == "nonstandard"
            || script.get("feepool").is_some()
        {
            continue;
        } else if refunds.as_ref().is_some_and(|r| r.contains(&i)) {
            Kind::Refund
        } else if i == 0 && has(TransactionTag::Stake) {
            Kind::Stake
        } else if has(TransactionTag::Coinbase) {
            match production {
                BlockProductionKind::Mined => Kind::Pow,
                BlockProductionKind::Staked => Kind::Pos,
            }
        } else if script["reserveoutput"].is_object() {
            Kind::ReservePayment
        } else {
            Kind::Payment
        };
        let size = script["hex"].as_str().map_or(0, |s| s.len() / 2);
        emit(kind, Some(i), size, script["addresses"][0].as_str());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::*;
    fn classify(raw: Value) -> Vec<Kind> {
        let system = crate::world::system_id("VRSC", crate::world::Network::Mainnet).unwrap();
        let store = ObjectStore {
            oracle: oracle::Oracle::new(system.as_ref(), None),
            workspace_system: Some(system),
            ..Default::default()
        };
        objects(
            &TransactionSummary {
                txid: "a".repeat(64),
                raw: Some(raw),
            },
            BlockProductionKind::Mined,
            &store,
        )
        .into_iter()
        .map(|o| o.kind)
        .collect()
    }
    #[test]
    fn waterfall_objects_prioritize_specific_protocol_evidence() {
        let remove = crate::world::base58_check(
            102,
            &crate::domain::decode_hex("16ed9d732d8886b1972dc8beb72df8e486b993d3").unwrap(),
        );
        let outputs = vec![
            json!({"identityprimary":{"identityaddress":VRSC.as_str(),"contentmultimap":{(remove.clone()):[{(remove):{"version":1,"action":4}}]}}}),
            json!({"identityprimary":{"identityaddress":notarization_ui::VETH_SYSTEM_ID}}),
            json!({"identityreservation":{"nameid":notarization_ui::VETH_SYSTEM_ID}}),
            json!({"commitmenthash":{"hash":"01"}}),
            json!({"currencydefinition":{"options":256}}),
            json!({"currencydefinition":{"options":2080}}),
            json!({"currencydefinition":{"options":32,"nativecurrencyid":{"type":9}}}),
            json!({"currencydefinition":{"options":1}}),
            json!({"reservetransfer":{"convert":true,"destinationcurrencyid":VRSC.as_str()}}),
            json!({"reservetransfer":{"convert":true,"currencyvalues":{(VRSC.as_str()):1}}}),
            json!({"reservetransfer":{"convert":true}}),
            json!({"reservetransfer":{"preconvert":true,"convert":true}}),
            json!({"reservetransfer":{"refund":true}}),
            json!({"reservetransfer":{"burnchangeprice":true}}),
            json!({"reserveoutput":{}}),
            json!({"reservedeposit":{}}),
            json!({"notaryevidence":{"version":1}}),
            json!({"type":"pubkeyhash"}),
            json!({"type":"nulldata"}),
            json!({"feepool":{}}),
        ];
        let raw = json!({"vShieldedSpend":[{}],"vShieldedOutput":[{},{}],"vout":outputs.into_iter().map(|script|json!({"scriptPubKey":script,"valueSat":5})).collect::<Vec<_>>()});
        assert_eq!(
            classify(raw),
            [
                ShieldIn,
                ShieldOut,
                ShieldOut,
                Oracle,
                Registration,
                Reveal,
                Commitment,
                Chain,
                Tokenized,
                Mapped,
                Currency,
                IntoVrsc,
                OutOfVrsc,
                Neutral,
                Preconvert,
                Refund,
                ReserveBurn,
                ReservePayment,
                Deposit,
                Evidence,
                Payment
            ]
        );
    }
    #[test]
    fn mixed_identity_outputs_keep_their_own_operations() {
        let raw = json!({"vout":[
            {"scriptPubKey":{"identityprimary":{"identityaddress":VRSC.as_str()}}},
            {"scriptPubKey":{"identityprimary":{"identityaddress":notarization_ui::VETH_SYSTEM_ID}}},
            {"scriptPubKey":{"identityadvancedreservation":{"nameid":notarization_ui::VETH_SYSTEM_ID}}},
            {"scriptPubKey":{"identityprimary":"invalid"}}
        ]});
        assert_eq!(classify(raw), [Update, Registration, Reveal]);
        let imported: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/vdex-identity-import.json"
        ))
        .unwrap();
        let kinds = classify(imported);
        assert!(kinds.contains(&LocalIn));
        assert!(!kinds.contains(&Update) && !kinds.contains(&Registration));
    }

    #[test]
    fn waterfall_process_direction_and_finalizations() {
        let mut outputs = Vec::new();
        let vdex = crate::world::system_id("vDEX", crate::world::Network::Mainnet).unwrap();
        for peer in [
            VRSC.as_str(),
            notarization_ui::VETH_SYSTEM_ID,
            vdex.as_ref(),
        ] {
            outputs.push(json!({"scriptPubKey":{"crosschainimport":{"sourcesystemid":peer}}}));
            outputs.push(json!({"scriptPubKey":{"crosschainexport":{"destinationsystemid":peer}}}));
        }
        for (key, code) in [
            ("finalizenotarization", 1),
            ("finalizenotarization", 129),
            ("finalizeexport", 2),
        ] {
            outputs.push(json!({"scriptPubKey":{(key):{"currencyid":VRSC.as_str(),"finalizationtype":code,"output":{"voutnum":0}}}}));
        }
        assert_eq!(
            classify(json!({"vout":outputs})),
            [
                LocalIn,
                LocalOut,
                GatewayIn,
                GatewayOut,
                PbaasIn,
                PbaasOut,
                Pending,
                Confirmed,
                Finalization
            ]
        );
    }
}
