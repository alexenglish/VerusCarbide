use super::*;

#[derive(Debug, Default)]
pub(super) struct List {
    pub visible: bool,
    pub selected: usize,
    pub result: Option<Result<Vec<Ban>, String>>,
}

#[derive(Debug)]
pub(super) struct Ban {
    pub address: String,
    ip: Option<IpAddr>,
    subnet: bool,
    until: Option<i64>,
    created: Option<i64>,
    reason: Option<String>,
    geo: Option<GeoLocation>,
}

impl List {
    pub fn rows(&self) -> &[Ban] {
        self.result
            .as_ref()
            .and_then(|r| r.as_deref().ok())
            .unwrap_or_default()
    }

    pub fn update(&mut self, result: Result<Vec<Ban>, String>) {
        if let Ok(rows) = &result {
            self.selected = self
                .rows()
                .get(self.selected)
                .and_then(|old| rows.iter().position(|row| row.address == old.address))
                .unwrap_or_else(|| self.selected.min(rows.len().saturating_sub(1)));
        }
        self.result = Some(result);
    }

    pub fn pins(&self) -> Vec<PeerMapPin> {
        self.rows()
            .iter()
            .enumerate()
            .filter_map(|(index, ban)| {
                let geo = ban.geo.as_ref()?;
                Some(PeerMapPin {
                    point: (geo.longitude, geo.latitude),
                    peer_id: index as i64 + 1,
                    selected: index == self.selected,
                    kind: if ban.subnet {
                        PeerMapPinKind::BannedSubnet
                    } else {
                        PeerMapPinKind::Banned
                    },
                })
            })
            .collect()
    }

    pub fn empty_text(&self) -> String {
        match &self.result {
            None => "Loading bans…".into(),
            Some(Err(error)) => format!("Ban list unavailable. {error}"),
            Some(Ok(_)) => "No banned addresses or subnets.".into(),
        }
    }

    pub fn detail(&self, theme: &Theme, address: &str) -> Vec<Line<'static>> {
        let Some(row) = self.rows().iter().find(|row| row.address == address) else {
            let status = if matches!(self.result, Some(Ok(_))) {
                "This entry is no longer on the daemon’s ban list.".into()
            } else {
                self.empty_text()
            };
            return vec![
                Line::raw(address.to_owned()),
                Line::styled(status, theme.warning()),
            ];
        };
        let field = |label: &'static str, value: Option<String>| {
            Line::from(vec![
                Span::styled(format!("{label}: "), theme.muted()),
                match value {
                    Some(value) => theme.value(label, value, Style::default()),
                    None => Span::styled("Not reported", theme.muted()),
                },
            ])
        };
        let timestamp = |t: i64| theme.format_time(t as u64);
        let duration = row
            .created
            .zip(row.until)
            .filter(|(start, end)| end >= start)
            .map(|(start, end)| human_duration(end - start));
        vec![
            field("Address", Some(row.address.clone())),
            field("Reason", row.reason.clone()),
            Line::raw(""),
            Line::styled("Ban period", theme.focused()),
            field("Created", row.created.map(timestamp)),
            field("Expires", row.until.map(timestamp)),
            field("Duration", duration),
            field("Remaining", row.remaining(current_unix_timestamp())),
            Line::raw(""),
            Line::styled("Geography", theme.focused()),
            field("Location", Some(row.location())),
            field("Provider", row.provider()),
        ]
    }
}

// Verus CSubNet::ToString emits a full netmask, including for single hosts.
// Accept CIDR as well. Unknown masks stay in the list without a map pin.
fn target(address: &str) -> Option<(IpAddr, bool)> {
    let (host, mask) = address
        .split_once('/')
        .map_or((address, None), |(ip, m)| (ip, Some(m)));
    let ip: IpAddr = host.parse().ok()?;
    let bits = if ip.is_ipv4() { 32 } else { 128 };
    let subnet = match mask {
        None => false,
        Some(m) => match m.parse::<u32>() {
            Ok(n) if n <= bits => n < bits,
            _ => match (ip, m.parse::<IpAddr>().ok()?) {
                (IpAddr::V4(_), IpAddr::V4(mask)) => u32::from(mask) != u32::MAX,
                (IpAddr::V6(_), IpAddr::V6(mask)) => u128::from(mask) != u128::MAX,
                _ => return None,
            },
        },
    };
    Some((ip, subnet))
}

impl Ban {
    pub fn parse(raw: Value, database: Option<&GeoIpDatabase>) -> Self {
        let address = raw["address"]
            .as_str()
            .unwrap_or("Unknown address")
            .to_owned();
        let parsed = target(&address);
        Self {
            address,
            ip: parsed.map(|(ip, _)| ip),
            subnet: parsed.is_some_and(|(_, subnet)| subnet),
            until: json_i64(&raw, "banned_until").filter(|t| *t > 0),
            created: json_i64(&raw, "ban_created").filter(|t| *t > 0),
            reason: raw["ban_reason"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            geo: parsed.and_then(|(ip, _)| database?.lookup(ip)),
        }
    }

    fn remaining(&self, now: i64) -> Option<String> {
        self.until.map(|end| {
            if end <= now {
                "Expired".into()
            } else {
                human_duration(end.saturating_sub(now))
            }
        })
    }

    fn location(&self) -> String {
        let place = location_label(self.geo.as_ref(), self.ip);
        if self.subnet {
            format!("Subnet (approx.) · {place}")
        } else {
            place
        }
    }

    fn provider(&self) -> Option<String> {
        let geo = self.geo.as_ref()?;
        match (geo.asn, &geo.organization) {
            (Some(n), Some(org)) => Some(format!("AS{n} {org}")),
            (Some(n), None) => Some(format!("AS{n}")),
            (_, org) => org.clone(),
        }
    }

    pub fn tile(&self, theme: &Theme, index: usize, width: u16, selected: bool) -> SummaryTile {
        let width = usize::from(width);
        let prefix = format!("[{}] ", index + 1);
        let remaining = self.remaining(current_unix_timestamp()).map_or_else(
            || "Expiry unknown".into(),
            |time| {
                if time == "Expired" {
                    time
                } else {
                    format!("{time} left")
                }
            },
        );
        let reason = self.reason.as_deref().unwrap_or("Reason unknown");
        let lines = vec![
            Line::from(vec![
                Span::styled(prefix.clone(), theme.negative()),
                theme.value_as(
                    "ban address",
                    truncate_middle(&self.address, width.saturating_sub(prefix.len())),
                    self.address.as_str(),
                    theme.link(),
                ),
            ]),
            Line::styled(truncate_end(&self.location(), width), theme.muted()),
            Line::raw(truncate_end(
                &self.provider().unwrap_or_else(|| "Provider unknown".into()),
                width,
            )),
            Line::from(vec![
                Span::styled(truncate_end(&remaining, width), theme.warning()),
                Span::raw(truncate_end(
                    &format!("  {reason}"),
                    width.saturating_sub(remaining.len()),
                )),
            ]),
        ];
        SummaryTile {
            title: None,
            selected,
            lines,
            alignment: Alignment::Left,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ban(address: &str) -> Ban {
        Ban::parse(json!({"address":address,"banned_until":2000}), None)
    }

    #[test]
    fn parses_verus_netmasks_and_prefixes() {
        for host in [
            "192.0.2.1",
            "192.0.2.1/32",
            "192.0.2.1/255.255.255.255",
            "2001:db8::1/128",
            "2001:db8::1/ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
        ] {
            assert!(!target(host).unwrap().1);
        }
        for subnet in [
            "192.0.2.0/24",
            "192.0.2.0/255.255.255.0",
            "2001:db8::/64",
            "2001:db8::/ffff:ffff:ffff:ffff:0:0:0:0",
        ] {
            assert!(target(subnet).unwrap().1);
        }
        for invalid in [
            "unknown",
            "192.0.2.0/33",
            "192.0.2.0/ffff::",
            "2001:db8::/129",
        ] {
            assert!(target(invalid).is_none());
        }
    }

    #[test]
    fn refresh_tracks_address_and_does_not_redirect_open_details() {
        let mut list = List::default();
        let theme = Theme::desert(crate::cli::EmojiMode::Off);
        let address = "192.0.2.1";
        list.update(Ok(vec![ban(address), ban("192.0.2.2")]));
        list.update(Ok(vec![ban("192.0.2.2"), ban(address)]));
        assert_eq!(list.selected, 1);
        list.update(Ok(vec![ban("192.0.2.2")]));
        assert_eq!(list.selected, 0);
        assert!(
            list.detail(&theme, address)[1]
                .to_string()
                .contains("no longer")
        );
        list.update(Err("unavailable".into()));
        assert!(list.rows().is_empty() && list.pins().is_empty());
        assert!(
            list.detail(&theme, address)[1]
                .to_string()
                .contains("unavailable")
        );
    }

    #[test]
    fn expiration_and_optional_fields_use_only_reported_times() {
        let mut list = List::default();
        let theme = Theme::desert(crate::cli::EmojiMode::Off);
        let row = Ban::parse(
            json!({"address":"192.0.2.2", "ban_created":1000, "banned_until":4600, "ban_reason":"test"}),
            None,
        );
        assert_eq!(row.remaining(4599).as_deref(), Some("1s"));
        assert_eq!(row.remaining(4600).as_deref(), Some("Expired"));
        list.update(Ok(vec![row]));
        let text: String = list
            .detail(&theme, "192.0.2.2")
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(text.contains("Duration: 1h 0m 0s") && text.contains("Reason: test"));
    }

    #[test]
    fn map_numbers_match_list_with_gaps_and_selected_subnet() {
        let mut host = ban("192.0.2.1");
        let mut subnet = ban("2001:db8::/64");
        host.geo = Some(GeoLocation {
            longitude: -90.0,
            ..Default::default()
        });
        subnet.geo = Some(GeoLocation {
            longitude: 90.0,
            asn: Some(64512),
            organization: Some("Example".into()),
            ..Default::default()
        });
        assert_eq!(subnet.provider().as_deref(), Some("AS64512 Example"));
        let mut list = List::default();
        list.update(Ok(vec![host, ban("127.0.0.1"), subnet]));
        list.selected = 2;
        let pins = list.pins();
        assert_eq!(pins.len(), 2);
        assert_eq!(pins[1].peer_id, 3);
        let theme = Theme::desert(crate::cli::EmojiMode::Off);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(80, 20)).unwrap();
        terminal
            .draw(|frame| render_peer_map_pins(frame, &theme, &pins, frame.area()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        for pin in &pins {
            let (x, y) = peer_map_pin_cell(pin, 80, 20);
            let cell = &buffer[(x as u16, y as u16)];
            if pin.selected {
                assert_eq!(cell.symbol(), "◇");
                assert_eq!(cell.bg, theme.accent);
            } else {
                assert_eq!(cell.symbol(), "×");
                assert_eq!(cell.fg, theme.negative);
            }
        }
    }
}
