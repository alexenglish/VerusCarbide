//! Oracle publications are operations on the identity's accumulated multimap.
//! Omission from a later version is not a deletion.
use crate::world::{Network, base58_check, decode_identity, name_hash};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

type Key = [u8; 20];

// CVDXF::GetDataKey derives a child of the literal "::" namespace separator.
fn vdxf(name: &str) -> Key {
    name_hash(&format!("{name}.::.vrsc."), Network::Mainnet).expect("static VDXF path")
}

static UPGRADES: LazyLock<Vec<Key>> = LazyLock::new(|| {
    [
        "optionalpbaasupgrade",
        "disabledefi",
        "enableoptimizedethproof",
        "resetnotarizationmodulo",
        "forceidentityupgrade",
        "forceidentityunlock",
        "preconvertreservetransferprecheck",
        "importpreconvertreservetransferprecheck",
        "disablepbaascrosschain",
        "disableearnednotarizations",
        "bridgecleanupwindowclosed",
        "magicnumberfix",
        "disablegatewaycrosschain",
        "pbaasupgrade",
        "pbaascrosschainproofupgrade",
    ]
    .map(|name| vdxf(&format!("system.upgradedata.{name}")))
    .to_vec()
});
static REMOVE: LazyLock<String> =
    LazyLock::new(|| base58_check(102, &vdxf("identity.multimapremove")));

#[derive(Debug, Clone)]
pub(super) struct Oracle {
    authority: String,
    scoped: String,
}

impl Oracle {
    pub(super) fn new(system: &str, configured: Option<&str>) -> Option<Self> {
        let authority = configured.unwrap_or(system);
        decode_identity(authority).ok()?;
        // CCrossChainRPCData::GetConditionID serializes the system first.
        let data = [decode_identity(system).ok()?, vdxf("system.upgradedata")].concat();
        let digest = Sha256::digest(Sha256::digest(data));
        let key = ripemd::Ripemd160::digest(Sha256::digest(digest));
        Some(Self {
            authority: authority.to_owned(),
            scoped: base58_check(102, &key),
        })
    }

    pub(super) fn transaction(&self, tx: &Value) -> bool {
        crate::domain::identity_operations(tx)
            .into_iter()
            .any(|(index, op)| {
                op == crate::domain::IdentityOperation::Update
                    && self.identity(&tx["vout"][index]["scriptPubKey"]["identityprimary"])
            })
    }

    pub(super) fn identity(&self, id: &Value) -> bool {
        if id["identityaddress"].as_str() != Some(self.authority.as_str()) {
            return false;
        }
        let map = &id["contentmultimap"];
        if map[&self.scoped].as_array().is_some_and(|entries| {
            entries
                .iter()
                .any(|v| v.as_str().and_then(descriptor).unwrap_or(false))
        }) {
            return true;
        }
        map[REMOVE.as_str()].as_array().is_some_and(|entries| {
            entries.iter().any(|v| {
                let action = &v[REMOVE.as_str()];
                if action["version"] != 1 {
                    return false;
                }
                match action["action"].as_u64() {
                    Some(4) => true,
                    Some(code @ 1..=3) => {
                        action["entrykey"] == self.scoped
                            && (code == 3
                                || action["valuehash"].as_str().is_some_and(|hash| {
                                    hash.len() == 64 && hash.bytes().all(|x| x.is_ascii_hexdigit())
                                }))
                    }
                    _ => false,
                }
            })
        })
    }
}

// CUpgradeDescriptor uses subtract-one VARINT, including the activation fields.
fn varint(input: &mut &[u8]) -> Option<u32> {
    let mut value = 0u32;
    loop {
        let (b, tail) = input.split_first()?;
        *input = tail;
        value = value.checked_mul(128)?.checked_add(u32::from(b & 127))?;
        if b & 128 == 0 {
            return Some(value);
        }
        value = value.checked_add(1)?;
    }
}

fn descriptor(hex: &str) -> Option<bool> {
    if !(48..=80).contains(&hex.len()) {
        return None;
    }
    let bytes = crate::domain::decode_hex(hex)?;
    let mut input = bytes.as_slice();
    if varint(&mut input)? != 1 {
        return None;
    }
    let _min_version = varint(&mut input)?;
    let (key, mut rest) = input.split_first_chunk::<20>()?;
    let height = varint(&mut rest)?;
    let time = varint(&mut rest)?;
    Some(rest.is_empty() && (height != 0 || time != 0) && UPGRADES.contains(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn oracle_scope_override_and_removals() {
        let system = crate::world::system_id("VRSC", Network::Mainnet)
            .unwrap()
            .to_string();
        let other = crate::world::system_id("vDEX", Network::Mainnet)
            .unwrap()
            .to_string();
        let default = Oracle::new(&system, None).unwrap();
        let custom = Oracle::new(&system, Some(&other)).unwrap();
        let foreign = Oracle::new(&other, None).unwrap();
        assert!(Oracle::new(&system, Some("invalid")).is_none());
        // Protocol vector from GetConditionID for VRSC and a synthetic DisableDeFi descriptor.
        assert_eq!(
            decode_identity(&custom.scoped).unwrap().as_slice(),
            crate::domain::decode_hex("fa4f1d0259c046966fb216c623f996adfa0a9673").unwrap()
        );
        let mut id = json!({"identityaddress":other,"contentmultimap":{(custom.scoped.clone()):["01005a9bd4179a3e0538ba9f90be7f231b69b0b588ba0100"]}});
        assert!(custom.identity(&id));
        assert!(!default.identity(&id));
        assert!(!foreign.identity(&id));
        for invalid in [
            "01",
            "010000000000000000000000000000000000000000000100",
            "01005a9bd4179a3e0538ba9f90be7f231b69b0b588ba0000",
        ] {
            id["contentmultimap"][&custom.scoped] = json!([invalid]);
            assert!(!custom.identity(&id));
        }
        id["contentmultimap"] = json!({});
        assert!(!custom.identity(&id));
        for code in 1..=4 {
            id["contentmultimap"] = json!({(REMOVE.as_str()):[{(REMOVE.as_str()):{"version":1,"action":code,"entrykey":custom.scoped,"valuehash":"ab".repeat(32)}}]});
            assert!(custom.identity(&id));
            assert_eq!(foreign.identity(&id), code == 4);
            assert!(!default.identity(&id));
        }
    }
}
