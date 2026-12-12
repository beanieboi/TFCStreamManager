//! The overlay feed (ADR 0011, 0012): the view of the match on the table, and
//! the template `/` serves.

use std::sync::{Arc, Weak};
use tokio::sync::watch;

use super::MatchStore;
use crate::competition::Scoreboard;
use crate::models::{OverlayView, Translations, Waiting};
use std::path::PathBuf;

#[derive(Clone)]
pub struct OverlayFeed {
    inner: Arc<Inner>,
}

struct Inner {
    store: MatchStore,
    view: watch::Sender<Option<OverlayView>>,
    selected_template: watch::Sender<Option<String>>,
    /// Seitenwechsel: the overlay shows side A on the right and B on the
    /// left. Only the view changes; the match and the server UI do not.
    swapped: watch::Sender<bool>,
    /// Tournament and table while Kickertool has no match for the table.
    /// Only shown without a match.
    waiting: watch::Sender<Option<Waiting>>,
    /// Fingerprint of the template files; a change reloads open pages.
    templates: watch::Sender<u64>,
}

impl OverlayFeed {
    /// Must be called inside a tokio runtime: it follows the match store.
    /// Names (e.g. of MTFV games) come from `translations.toml`, read on
    /// every update so edits apply without a restart.
    pub fn new(store: MatchStore, translations: PathBuf) -> Self {
        let mut store_rx = store.subscribe();
        let swapped = watch::channel(false).0;
        let mut swapped_rx = swapped.subscribe();
        let waiting = watch::channel(None).0;
        let mut waiting_rx = waiting.subscribe();
        let view_of =
            move |scoreboard: Option<&Scoreboard>, swapped: bool, waiting: Option<&Waiting>| {
                let Some(scoreboard) = scoreboard else {
                    return waiting.map(OverlayView::waiting);
                };
                let translations = Translations::load_or_bundled(&translations);
                let mut view = OverlayView::from_scoreboard(scoreboard, &translations);
                if swapped {
                    view.swap_sides();
                }
                Some(view)
            };
        let initial = view_of(store_rx.borrow_and_update().as_ref(), false, None);
        let inner = Arc::new(Inner {
            store,
            view: watch::channel(initial).0,
            selected_template: watch::channel(None).0,
            swapped,
            waiting,
            templates: watch::channel(0).0,
        });

        let weak: Weak<Inner> = Arc::downgrade(&inner);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    changed = store_rx.changed() => if changed.is_err() { break },
                    changed = swapped_rx.changed() => if changed.is_err() { break },
                    changed = waiting_rx.changed() => if changed.is_err() { break },
                }
                let Some(inner) = weak.upgrade() else { break };
                let swapped = *swapped_rx.borrow_and_update();
                let waiting = waiting_rx.borrow_and_update().clone();
                let view = view_of(
                    store_rx.borrow_and_update().as_ref(),
                    swapped,
                    waiting.as_ref(),
                );
                // A lineup change for a later game leaves the view as it is.
                inner.view.send_if_modified(|current| {
                    let changed = *current != view;
                    *current = view;
                    changed
                });
            }
        });

        Self { inner }
    }

    pub fn store(&self) -> &MatchStore {
        &self.inner.store
    }

    pub fn subscribe(&self) -> watch::Receiver<Option<OverlayView>> {
        self.inner.view.subscribe()
    }

    /// Set by the Kickertool poll while it waits for a match.
    pub fn waiting(&self) -> &watch::Sender<Option<Waiting>> {
        &self.inner.waiting
    }

    /// Seitenwechsel: whether the overlay shows the sides exchanged.
    pub fn sides_swapped(&self) -> bool {
        *self.inner.swapped.borrow()
    }

    pub fn set_sides_swapped(&self, swapped: bool) {
        self.inner.swapped.send_if_modified(|current| {
            let changed = *current != swapped;
            *current = swapped;
            changed
        });
    }

    /// Exchanges the sides; returns whether they are swapped now.
    pub fn toggle_sides(&self) -> bool {
        let mut swapped = false;
        self.inner.swapped.send_modify(|current| {
            *current = !*current;
            swapped = *current;
        });
        swapped
    }

    /// For the window's button: the sides can be swapped remotely too.
    pub fn subscribe_sides_swapped(&self) -> watch::Receiver<bool> {
        self.inner.swapped.subscribe()
    }

    /// The competition of the match on the table, if there is one.
    #[cfg(test)]
    pub fn competition(&self) -> Option<crate::competition::CompetitionKind> {
        self.inner.store.scoreboard().map(|s| s.competition)
    }

    /// The overlay selection key of the match on the table: its competition,
    /// and for MTFV also its format (`mtfv:race`, `mtfv:sets`), which the
    /// league decides. For Kickertool and Frei the template decides the
    /// format instead.
    pub fn overlay_key(&self) -> Option<String> {
        self.inner.store.scoreboard().map(|s| overlay_key(&s))
    }

    /// The template `/` serves. A change tells open `/` pages to reload.
    pub fn set_selected_template(&self, id: Option<String>) {
        self.inner.selected_template.send_if_modified(|current| {
            let changed = *current != id;
            *current = id;
            changed
        });
    }

    pub fn selected_template(&self) -> Option<String> {
        self.inner.selected_template.borrow().clone()
    }

    pub fn subscribe_selected_template(&self) -> watch::Receiver<Option<String>> {
        self.inner.selected_template.subscribe()
    }

    /// Records the template files' fingerprint. The first one only sets it;
    /// a later change tells every open page to reload.
    pub fn set_templates_fingerprint(&self, fingerprint: u64) {
        self.inner.templates.send_if_modified(|current| {
            let first = *current == 0;
            let changed = *current != fingerprint;
            *current = fingerprint;
            changed && !first
        });
    }

    pub fn subscribe_templates(&self) -> watch::Receiver<u64> {
        self.inner.templates.subscribe()
    }
}

/// The overlay selection key of a match: its competition with what decides
/// the template. For MTFV that is the league's format (`mtfv:race`,
/// `mtfv:sets`); for Kickertool the players per side
/// (`kickertool:singles`), as its format follows the template; for Frei the
/// kind chosen (`manual:singles`, `manual:doubles`, `manual:race`).
pub fn overlay_key(scoreboard: &crate::competition::Scoreboard) -> String {
    use crate::competition::{CompetitionKind, Format};
    let players = if scoreboard.unit.singles {
        "singles"
    } else {
        "doubles"
    };
    match (scoreboard.competition, scoreboard.format) {
        (CompetitionKind::Mtfv, Format::Race { .. }) => "mtfv:race".to_owned(),
        (CompetitionKind::Mtfv, _) => "mtfv:sets".to_owned(),
        (CompetitionKind::Manual, Format::Race { .. }) => "manual:race".to_owned(),
        (competition, _) => format!("{}:{players}", competition.key()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::competition::test_support::sample_match;
    use crate::competition::{CompetitionKind, Event, Side};
    use crate::test_support::within_2s;

    #[tokio::test]
    async fn the_view_follows_the_match_on_the_table() {
        let store = MatchStore::in_memory();
        let feed = OverlayFeed::new(store.clone(), "/nonexistent".into());
        let mut rx = feed.subscribe();
        assert!(rx.borrow_and_update().is_none());
        assert_eq!(feed.competition(), None);

        store.replace(Some(sample_match())).await;
        within_2s(rx.wait_for(|v| v.is_some())).await.unwrap();
        assert_eq!(feed.competition(), Some(CompetitionKind::Manual));

        store
            .apply(Event::Goal { side: Side::Home }, 0)
            .await
            .unwrap();
        within_2s(rx.wait_for(|v| v.as_ref().is_some_and(|v| v.fields["scoreA"] == "1")))
            .await
            .unwrap();

        store.replace(None).await;
        within_2s(rx.wait_for(|v| v.is_none())).await.unwrap();
    }

    #[tokio::test]
    async fn seitenwechsel_swaps_the_view_but_not_the_match() {
        let store = MatchStore::in_memory();
        store.replace(Some(sample_match())).await;
        store
            .apply(Event::Goal { side: Side::Home }, 0)
            .await
            .unwrap();
        let feed = OverlayFeed::new(store.clone(), "/nonexistent".into());
        let mut rx = feed.subscribe();
        let score = |v: &Option<OverlayView>| {
            let f = &v.as_ref().unwrap().fields;
            (f["scoreA"].clone(), f["scoreB"].clone())
        };
        assert_eq!(score(&rx.borrow_and_update()), ("1".into(), "0".into()));

        feed.set_sides_swapped(true);
        assert!(feed.sides_swapped());
        within_2s(rx.wait_for(|v| score(v) == ("0".into(), "1".into())))
            .await
            .unwrap();
        assert_eq!(
            store.scoreboard().unwrap().home.score,
            1,
            "the match is unchanged"
        );

        store
            .apply(Event::Goal { side: Side::Home }, 1)
            .await
            .unwrap();
        within_2s(rx.wait_for(|v| score(v) == ("0".into(), "2".into())))
            .await
            .unwrap();

        feed.set_sides_swapped(false);
        within_2s(rx.wait_for(|v| score(v) == ("2".into(), "0".into())))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn waiting_shows_only_without_a_match() {
        let store = MatchStore::in_memory();
        let feed = OverlayFeed::new(store.clone(), "/nonexistent".into());
        let mut rx = feed.subscribe();
        let state = |v: &Option<OverlayView>| v.as_ref().map(|v| v.fields["state"].clone());

        feed.waiting().send_replace(Some(Waiting {
            tournament: "Cup".into(),
            table: "Tisch 1".into(),
            check_in: false,
        }));
        let view = within_2s(rx.wait_for(|v| v.is_some()))
            .await
            .unwrap()
            .clone()
            .unwrap();
        assert_eq!(view.source, "kickertool");
        assert_eq!(view.fields["state"], "waiting");
        assert_eq!(view.fields["tournamentName"], "Cup");
        assert_eq!(view.fields["table"], "Tisch 1");
        assert_eq!(view.fields["scoreA"], "");

        store.replace(Some(sample_match())).await;
        within_2s(rx.wait_for(|v| state(v).as_deref() == Some("running")))
            .await
            .unwrap();
        store.replace(None).await;
        within_2s(rx.wait_for(|v| state(v).as_deref() == Some("waiting")))
            .await
            .unwrap();
        feed.waiting().send_replace(Some(Waiting {
            check_in: true,
            ..Default::default()
        }));
        within_2s(rx.wait_for(|v| state(v).as_deref() == Some("check-in")))
            .await
            .unwrap();
        feed.waiting().send_replace(None);
        within_2s(rx.wait_for(|v| v.is_none())).await.unwrap();
    }

    #[tokio::test]
    async fn starts_with_a_restored_match() {
        let store = MatchStore::in_memory();
        store.replace(Some(sample_match())).await;
        let feed = OverlayFeed::new(store, "/nonexistent".into());
        assert!(feed.subscribe().borrow().is_some());
    }

    #[tokio::test]
    async fn template_edits_notify_after_the_first_fingerprint() {
        let feed = OverlayFeed::new(MatchStore::in_memory(), "/nonexistent".into());
        let rx = feed.subscribe_templates();
        feed.set_templates_fingerprint(7);
        assert!(!rx.has_changed().unwrap(), "the first one is the baseline");
        feed.set_templates_fingerprint(7);
        assert!(!rx.has_changed().unwrap());
        feed.set_templates_fingerprint(8);
        assert!(rx.has_changed().unwrap());
    }

    #[test]
    fn the_key_names_what_decides_the_template() {
        use crate::competition::test_support::{frei, kickertool};
        use crate::competition::{Competition, MatchFormat};
        let single = |competition, singles| {
            let mut m = frei(MatchFormat::Sets {}, singles);
            m.competition = competition;
            overlay_key(&m.scoreboard())
        };
        assert_eq!(single(kickertool(), true), "kickertool:singles");
        assert_eq!(single(kickertool(), false), "kickertool:doubles");
        assert_eq!(single(Competition::Manual, true), "manual:singles");
        assert_eq!(
            overlay_key(&sample_match().scoreboard()),
            "manual:race",
            "a Frei race is a race, whoever plays"
        );
    }

    #[tokio::test]
    async fn selected_template_changes_only_on_a_new_id() {
        let feed = OverlayFeed::new(MatchStore::in_memory(), "/nonexistent".into());
        let mut rx = feed.subscribe_selected_template();
        feed.set_selected_template(Some("a".into()));
        assert!(rx.has_changed().unwrap());
        rx.borrow_and_update();
        feed.set_selected_template(Some("a".into()));
        assert!(!rx.has_changed().unwrap());
    }
}
