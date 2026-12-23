use super::*;

fn ink(shade: usize) -> Style {
    Style::default()
        .bg(paint::background())
        .fg(paint::color(shade))
}

// Mempool arrivals precede the confirmed formations in the legend.
const LEGEND_LEN: usize = 1 + Kind::ALL.len();

impl View {
    pub(in crate::app) fn key(&mut self, code: KeyCode, height: u16) -> bool {
        if let Some(index) = &mut self.legend {
            let page = usize::from(height.saturating_sub(5).max(1));
            let last = LEGEND_LEN - 1;
            match code {
                KeyCode::Char('?') | KeyCode::Esc => self.legend = None,
                KeyCode::Down | KeyCode::Char('j') => *index = (*index + 1).min(last),
                KeyCode::Up | KeyCode::Char('k') => *index = index.saturating_sub(1),
                KeyCode::PageDown => *index = (*index + page).min(last),
                KeyCode::PageUp => *index = index.saturating_sub(page),
                KeyCode::Home => *index = 0,
                KeyCode::End => *index = last,
                _ => return false,
            }
        } else {
            match code {
                KeyCode::Char('?') => self.legend = Some(0),
                KeyCode::Char(' ') => self.paused = !self.paused,
                KeyCode::Char('n') => self.labels = !self.labels,
                KeyCode::Char('d') => self.diagnostics = !self.diagnostics,
                _ => return false,
            }
        }
        true
    }

    pub(in crate::app) fn render(&self, frame: &mut Frame<'_>, config: &Config, state: &AppState) {
        let area = frame.area();
        if area.is_empty() {
            return;
        }
        frame.render_widget(Paragraph::new("").style(ink(8)), area);
        if let Some(selected) = self.legend {
            self.render_legend(frame, selected);
            return;
        }
        let mut canvas = paint::Canvas::new(frame.buffer_mut(), area, self.elapsed);
        for s in &self.spurts {
            if s.head >= 0. {
                canvas.spurt(s.column, s.head as i32, &s.txid);
            }
        }
        let mut labels = Vec::new();
        for fall in &self.active {
            if let Some((x, y)) = canvas.fall(fall)
                && self.labels
            {
                labels.push((x, y, fall.object.kind.shape().label));
            }
        }
        let buf = frame.buffer_mut();
        let mut occupied = HashSet::new();
        for (x, y, label) in labels.into_iter().rev() {
            let width = label.len() as u16;
            let left = if x.saturating_add(width + 2) <= area.width {
                x + 2
            } else if x > width {
                x - width - 1
            } else {
                continue;
            };
            if (left..left + width).any(|c| occupied.contains(&(c, y))) {
                continue;
            }
            occupied.extend((left..left + width).map(|c| (c, y)));
            buf.set_string(left, y, label, ink(19));
        }
        let control = &config.daemon.control;
        let enabled = control.state() != crate::sources::ConnectionState::Disabled;
        let feed = control.zmq.header_status(enabled, control.polling());
        let status = if enabled && state.tip.healthy {
            "connected"
        } else if enabled {
            "waiting"
        } else {
            "offline"
        };
        let chain = chain_display_name(config, &state.store);
        let pause = if self.paused { "PAUSED  " } else { "" };
        let mut lines = vec![format!("{pause}{chain}  {status}  {feed}")];
        if self.diagnostics {
            let block = self.live.last_block.map_or_else(
                || "waiting".into(),
                |at| format!("{:.0}s ago", at.elapsed().as_secs_f32()),
            );
            let age = self
                .queue
                .front()
                .map_or(0., |b| b.received.elapsed().as_secs_f32());
            lines.push(format!(
                "Queue {} objects / {} tx   oldest {age:.1}s   target {:.1}/s   last 5s {:.1}/s",
                self.waiting,
                self.queue.len(),
                self.rate,
                self.admitted.len() as f32 / 5.0
            ));
            lines.push(format!(
                "Active {}   capped {}   mempool {}   height {}",
                self.active.len(),
                self.capped,
                state.mempool.entries.len(),
                state
                    .tip
                    .height
                    .map_or_else(|| "—".into(), |h| h.to_string())
            ));
            lines.push(format!(
                "Last block {block}   verbose reads {}   incomplete {}",
                self.live.fallbacks, self.live.incomplete
            ));
        }
        for (i, line) in lines.iter().take(usize::from(area.height)).enumerate() {
            buf.set_stringn(
                0,
                i as u16,
                line,
                usize::from(area.width),
                ink(if i == 0 && !self.paused { 5 } else { 19 }),
            );
        }
    }

    fn render_legend(&self, frame: &mut Frame<'_>, selected: usize) {
        let area = frame.area();
        let rows = usize::from(area.height.saturating_sub(5).max(1));
        let start = selected
            .saturating_sub(rows / 2)
            .min(LEGEND_LEN.saturating_sub(rows));
        let mut lines = vec![
            Line::styled(
                format!("Waterfall   {}/{}", selected + 1, LEGEND_LEN),
                ink(11),
            ),
            Line::raw(""),
        ];
        let labels =
            std::iter::once("Mempool transaction").chain(Kind::ALL.iter().map(|k| k.shape().label));
        for (i, label) in labels.enumerate().skip(start).take(rows) {
            let marker = if i == selected { "> " } else { "  " };
            lines.push(Line::styled(
                format!("{marker}{label}"),
                ink(if i == selected { 11 } else { 18 }),
            ));
        }
        frame.render_widget(Paragraph::new(lines), area);
        if area.width > 35 && area.height > 6 {
            let preview = Rect::new(27, 1, area.width - 27, area.height - 4);
            let mut canvas = paint::Canvas::new(frame.buffer_mut(), preview, self.elapsed);
            if selected == 0 {
                let head = if self.paused {
                    i32::from(preview.height / 2)
                } else {
                    (self.elapsed * Spurt::speed(preview.height)) as i32
                        % (i32::from(preview.height) + 4)
                };
                canvas.spurt(u32::from(preview.width / 2), head, "a7c3");
            } else {
                let obj = Object {
                    kind: Kind::ALL[selected - 1],
                    glyphs: "0123456789abcdef".into(),
                    output: None,
                    bytes: 0,
                };
                let mut fall = paint::Fall::new(obj, preview, 26);
                fall.preview(if self.paused { 2. } else { self.elapsed });
                canvas.fall(&fall);
            }
        }
        if area.height >= 5 {
            let footer = Rect::new(0, area.height - 2, area.width, 2);
            frame.render_widget(Paragraph::new("j/k preview   ? or Esc close   B +bookmark   q quit\nSpace pause   n labels   d diagnostics   Esc back").style(ink(19)),footer);
        }
    }
}
