//! Live network activity. The collection clock keeps running while motion is paused.
mod classify;
mod live;
mod paint;
mod shapes;
mod ui;

use live::Live;
pub(super) use live::{drive, finish};

pub(super) fn screen() -> Screen {
    Screen::Waterfall(Box::default())
}

use super::*;
use shapes::Kind;

const MAX_OUTPUTS: usize = 10;
#[derive(Debug, Clone)]
struct Object {
    kind: Kind,
    bytes: usize,
    glyphs: Arc<str>,
    output: Option<usize>,
}

#[derive(Debug, Clone)]
struct Batch {
    id: Txid,
    received: Instant,
    objects: VecDeque<Object>,
}

#[derive(Debug, Clone)]
struct Spurt {
    txid: Txid,
    column: u32,
    head: f32,
}

impl Spurt {
    fn speed(height: u16) -> f32 {
        (f32::from(height) * 0.34).max(4.)
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct View {
    live: Live,
    membership_ready: bool,
    paused: bool,
    labels: bool,
    diagnostics: bool,
    legend: Option<usize>,
    last_tick: Option<Instant>,
    elapsed: f32,
    credit: f32,
    admitted: VecDeque<Instant>,
    rate: f32,
    queue: VecDeque<Batch>,
    ids: HashSet<Txid>,
    waiting: usize,
    capped: usize,
    active: Vec<paint::Fall>,
    spurts: Vec<Spurt>,
}

impl View {
    pub(super) fn baseline(&mut self, tip: &ChainTipStatus) {
        self.live.height = tip.height.filter(|_| tip.healthy);
    }
    fn enqueue(&mut self, id: Txid, received: Instant, objects: Vec<Object>) {
        if objects.is_empty() || !self.ids.insert(id.clone()) {
            return;
        }
        // Keep the first ten outputs by priority, then emit in transaction order.
        // Inputs and transaction-wide evidence do not consume output slots.
        let mut outputs: Vec<_> = objects
            .iter()
            .enumerate()
            .filter(|(_, obj)| obj.output.is_some())
            .map(|(i, obj)| (matches!(obj.kind, Kind::Payment | Kind::ReservePayment), i))
            .collect();
        let mut objects = VecDeque::from(objects);
        if outputs.len() > MAX_OUTPUTS {
            self.capped += outputs.len() - MAX_OUTPUTS;
            outputs.sort_by_key(|&(ordinary, _)| ordinary);
            let keep = &outputs[..MAX_OUTPUTS];
            let mut index = 0;
            objects.retain(|obj| {
                let take = obj.output.is_none() || keep.iter().any(|&(_, i)| index == i);
                index += 1;
                take
            });
        }
        self.waiting += objects.len();
        self.queue.push_back(Batch {
            id,
            received,
            objects,
        });
    }
    pub(super) fn membership(&mut self, previous: &[MempoolEntry], current: &[MempoolEntry]) {
        if !self.membership_ready {
            self.membership_ready = true;
            return;
        }
        let known: HashSet<_> = previous.iter().map(|e| e.txid.as_str()).collect();
        for entry in current {
            if !known.contains(entry.txid.as_str()) {
                self.spurt(entry.txid.clone());
            }
        }
    }
    fn spurt(&mut self, txid: Txid) {
        self.spurts.push(Spurt {
            txid,
            column: rand::random(),
            head: -1.,
        });
    }
    pub(super) fn tick(&mut self, now: Instant, area: Rect) {
        let dt = self.last_tick.replace(now).map_or(0., |then| {
            now.saturating_duration_since(then).as_secs_f32().min(0.15)
        });
        while self
            .admitted
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= Duration::from_secs(5))
        {
            self.admitted.pop_front();
        }
        if self.paused {
            self.rate = 0.;
            return;
        }
        self.elapsed += dt;
        self.spurts.retain_mut(|s| {
            let step = dt * Spurt::speed(area.height);
            s.head = if s.head < 0. {
                0.
            } else if s.head < 4. {
                s.head + step.min(1.)
            } else {
                s.head + step
            };
            s.head < f32::from(area.height) + 4.
        });
        self.active.retain_mut(|a| {
            a.age += dt;
            a.alive()
        });
        self.rate = (1.8 + 0.11 * self.waiting as f32).min(10.);
        self.credit = if self.waiting == 0 {
            0.
        } else {
            (self.credit + self.rate * dt).min(2.)
        };
        while self.credit >= 1. {
            let Some(batch) = self.queue.front_mut() else {
                break;
            };
            let object = batch.objects.pop_front().expect("nonempty batch");
            self.waiting -= 1;
            self.admitted.push_back(now);
            if batch.objects.is_empty() {
                self.ids.remove(&batch.id);
                self.queue.pop_front();
            }
            self.active
                .push(paint::Fall::new(object, area, rand::random()));
            self.credit -= 1.;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn object(kind: Kind, output: Option<usize>) -> Object {
        Object {
            kind,
            bytes: 0,
            glyphs: Arc::from("0123456789abcdef"),
            output,
        }
    }
    #[test]
    fn waterfall_queue_preserves_order_and_protects_special_outputs() {
        let now = Instant::now();
        let area = Rect::new(0, 0, 80, 24);
        let mut view = View {
            paused: true,
            ..View::default()
        };
        let mut objs = vec![object(Kind::ShieldIn, None)];
        objs.extend((0..100).map(|i| object(Kind::Payment, Some(i))));
        objs.push(object(Kind::Oracle, Some(100)));
        view.enqueue("a".into(), now, objs);
        view.enqueue("b".into(), now, vec![object(Kind::Stake, Some(0))]);
        view.spurt("abcdef".into());
        view.tick(now, area);
        assert!(view.active.is_empty());
        assert_eq!(view.waiting, 12);
        assert_eq!(view.capped, 91);
        view.paused = false;
        view.tick(now + Duration::from_millis(50), area);
        assert_eq!(view.spurts[0].head, 0.);
        for i in 2..=10 {
            view.tick(now + Duration::from_millis(i * 50), area);
        }
        view.enqueue("a".into(), now, vec![object(Kind::Payment, Some(1))]);
        assert_eq!(view.queue.len(), 2);
        assert_eq!(view.active[0].object.kind, Kind::ShieldIn);
        let start_rate = view.rate;
        let mut admitted = vec![view.active[0].object.kind];
        for i in 11..=110 {
            let before = view.waiting;
            view.tick(now + Duration::from_millis(i * 50), area);
            if view.waiting < before {
                admitted.push(view.active.last().unwrap().object.kind);
            }
        }
        assert!(view.rate < start_rate);
        assert!(view.ids.is_empty());
        assert_eq!(&admitted[1..10], &[Kind::Payment; 9]);
        assert_eq!(&admitted[10..], &[Kind::Oracle, Kind::Stake]);
    }
    #[test]
    fn waterfall_every_formation_draws_and_expires() {
        for (w, h) in [(1, 1), (40, 16), (160, 60)] {
            let area = Rect::new(0, 0, w, h);
            for &kind in Kind::ALL {
                let mut buf = ratatui::buffer::Buffer::empty(area);
                let mut canvas = paint::Canvas::new(&mut buf, area, 0.);
                let mut fall = paint::Fall::new(object(kind, Some(0)), area, 25);
                assert!(canvas.fall(&fall).is_some(), "{kind:?}");
                for i in 1..=100 {
                    fall.age = i as f32 * 0.7;
                    canvas.fall(&fall);
                }
                assert!(!fall.alive(), "{kind:?}");
            }
        }
    }
    #[test]
    fn waterfall_search_controls_and_terminal_sizes() {
        use ratatui::backend::TestBackend;
        let mut state = super::super::tests::regression_state();
        let config = super::super::tests::regression_config();
        let theme = Theme::desert(crate::cli::EmojiMode::Off);
        let (tx, mut rx) = unbounded_channel();
        for other in ["🐇@", "🐰@@", "x🐇"] {
            assert!(!crate::bookmarks::waterfall_query(other));
        }
        for query in ["🐇", "🐰"] {
            state.screen = Screen::Dashboard;
            begin_search(&mut state);
            state.search.query = query.into();
            submit_search(&mut state, &config, &tx);
            assert!(rx.try_recv().is_err());
            assert!(!state.search.active);
            let Screen::Waterfall(view) = &mut state.screen else {
                panic!()
            };
            assert!(view.key(KeyCode::Char('d'), 25));
            assert!(view.key(KeyCode::Char('n'), 25));
            assert!(view.key(KeyCode::Char(' '), 25));
            assert!(view.diagnostics && view.labels && view.paused);
            for (w, h) in [(1, 1), (30, 12), (125, 46)] {
                let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
                for key in [
                    None,
                    Some(KeyCode::Char('?')),
                    Some(KeyCode::End),
                    Some(KeyCode::Esc),
                ] {
                    if let Some(key) = key
                        && let Screen::Waterfall(view) = &mut state.screen
                    {
                        assert!(view.key(key, h));
                    }
                    terminal
                        .draw(|frame| {
                            render(frame, &config, &theme, &state, false);
                        })
                        .unwrap();
                    let output = terminal
                        .backend()
                        .buffer()
                        .content
                        .iter()
                        .map(|c| c.symbol())
                        .collect::<String>();
                    if w > 40 {
                        if matches!(key, Some(KeyCode::Char('?') | KeyCode::End)) {
                            assert!(output.contains("Waterfall"));
                            assert!(output.contains("preview"));
                            if key == Some(KeyCode::Char('?')) {
                                assert!(output.contains("> Mempool transaction"));
                                let buf = terminal.backend().buffer();
                                let x = 27 + (w - 27) / 2;
                                let y = 1 + (h - 4) / 2;
                                let trail =
                                    (0..4).map(|d| buf[(x, y - d)].symbol()).collect::<String>();
                                assert_eq!(trail, "a7c3");
                            } else {
                                assert!(output.contains("> Export finalization"));
                            }
                        } else {
                            assert!(output.contains("PAUSED"));
                            assert!(output.contains("Queue 0 objects"));
                        }
                    }
                }
            }
            navigate_back_or_dashboard(&mut state);
            assert!(matches!(state.screen, Screen::Dashboard));
        }
    }
    #[test]
    fn waterfall_membership_only_emits_new_arrivals_after_baseline() {
        let mut state = super::super::tests::regression_state();
        push_screen(&mut state, screen());
        assert!(state.mempool.needs_refresh);
        for (ids, count) in [("a", 0), ("ab", 1), ("ab", 1), ("b", 1), ("bc", 2)] {
            let started = Instant::now();
            state.mempool.loading_since = Some(started);
            let data = ids
                .chars()
                .map(|id| (id.to_string().repeat(64), json!({"size":100})))
                .collect();
            apply_app_event(
                &mut state,
                AppEvent::MempoolRefresh {
                    started,
                    result: Ok(parse_mempool_snapshot(data)),
                },
            );
            let Screen::Waterfall(view) = &mut state.screen else {
                panic!()
            };
            assert_eq!(view.spurts.len(), count);
            view.paused = true;
        }
        let Screen::Waterfall(view) = &mut state.screen else {
            panic!()
        };
        assert!(view.spurts.iter().all(|s| s.head < 0.));
        view.paused = false;
        view.tick(Instant::now(), Rect::new(0, 0, 100, 40));
        assert!(view.spurts.iter().all(|s| s.head == 0.));
    }

    #[test]
    fn waterfall_ten_minute_bursts_are_metered_without_loss() {
        let mut view = View::default();
        let origin = Instant::now();
        let area = Rect::new(0, 0, 120, 40);
        let mut peak = 0;
        let mut total = 0;
        // 80 objects every ten seconds, followed by a quiet minute.
        for frame in 0..13_200 {
            let now = origin + Duration::from_millis(frame * 50);
            if frame < 12_000 && frame % 200 == 0 {
                for i in 0..8 {
                    view.enqueue(
                        format!("{frame}-{i}"),
                        now,
                        (0..10).map(|i| object(Kind::Payment, Some(i))).collect(),
                    );
                }
            }
            peak = peak.max(view.waiting);
            let before = view.waiting;
            view.tick(now, area);
            total += before - view.waiting;
            assert!(view.admitted.len() <= 51);
        }
        assert_eq!(total, 4800);
        assert_eq!(view.capped, 0);
        assert!(view.queue.is_empty() && view.active.is_empty());
        assert!(peak < 160);
        println!("Peak queue {peak} objects");
    }
}
