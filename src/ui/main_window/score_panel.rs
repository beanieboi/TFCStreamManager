//! Live scores from the server UI, for every competition (ADR 0012). The
//! panel sends the same commands as the tablet. Goals are counted; sets are
//! entered by hand, because set rules (overtime in the last set) vary.

use gtk4::prelude::*;
use std::rc::Rc;

use super::score_view::{ScoreView, no_match_title};
use super::{CounterRows, MainWindow, ServerContext};
use crate::competition::{CommandError, Competition, Event, Format, Scoreboard, Side, TableMatch};
use crate::models::Waiting;

impl MainWindow {
    /// Runs a command on the match on the table and shows a refusal.
    pub(super) fn run_command(
        context: &ServerContext,
        f: impl FnOnce(&mut TableMatch, u64) -> Result<(), CommandError>,
    ) {
        let result = context
            .runtime
            .block_on(crate::services::match_store::ORIGIN.scope(
                "server UI".to_owned(),
                context.match_services.store.mutate_current(f),
            ));
        let message = match result {
            Ok(_) => String::new(),
            Err(e) => {
                tracing::debug!("Command refused: {e}");
                format!("Nicht möglich: {e}")
            }
        };
        context.score.error.set_text(&message);
    }

    /// Wires +1 and -1 per side of one counter.
    fn connect_counter(
        context: &Rc<ServerContext>,
        rows: &CounterRows,
        add: fn(Side) -> Event,
        sub: fn(&mut TableMatch, Side, u64) -> Result<(), CommandError>,
    ) {
        for side in [Side::Home, Side::Away] {
            let ctx = Rc::clone(context);
            rows.add_button(side).connect_clicked(move |_| {
                Self::run_command(&ctx, |m, revision| m.apply(add(side), revision));
            });
            let ctx = Rc::clone(context);
            rows.sub_button(side).connect_clicked(move |_| {
                Self::run_command(&ctx, |m, revision| sub(m, side, revision));
            });
        }
    }

    pub(super) fn connect_score_panel(context: Rc<ServerContext>) {
        let panel = &context.score;
        // -1 goal: a correction to one less, logged and undoable.
        Self::connect_counter(
            &context,
            &panel.goals,
            |side| Event::Goal { side },
            |m, side, revision| {
                let sb = m.scoreboard();
                match one_less(side, (sb.home.score, sb.away.score)) {
                    Some((home, away)) => m.apply(Event::Correct { home, away }, revision),
                    None => Ok(()),
                }
            },
        );
        // -1 set: in an MTFV game the last set is reopened; in a single
        // game the count is corrected.
        Self::connect_counter(
            &context,
            &panel.sets,
            |side| Event::SetWon { side },
            |m, side, revision| {
                if matches!(m.format, Format::Sets { .. }) {
                    return m.reopen_set(side, revision);
                }
                let sb = m.scoreboard();
                let sets = sb.home.game_sets.zip(sb.away.game_sets).unwrap_or_default();
                match one_less(side, sets) {
                    Some((home, away)) => m.apply(Event::CorrectSets { home, away }, revision),
                    None => Ok(()),
                }
            },
        );

        // -1 timeout: a correction to one less, logged and undoable.
        Self::connect_counter(
            &context,
            &panel.timeouts,
            |side| Event::Timeout { side },
            |m, side, revision| {
                let sb = m.scoreboard();
                match one_less(side, (sb.home.timeouts, sb.away.timeouts)) {
                    Some((home, away)) => m.apply(Event::CorrectTimeouts { home, away }, revision),
                    None => Ok(()),
                }
            },
        );

        let ctx = Rc::clone(&context);
        let button = panel.swap_sides_button.clone();
        let mut swapped = ctx.overlay.subscribe_sides_swapped();
        button.set_active(*swapped.borrow_and_update());
        // Swapped by a remote control: the button follows.
        glib::spawn_future_local(async move {
            while swapped.changed().await.is_ok() {
                let now = *swapped.borrow_and_update();
                button.set_active(now);
            }
        });
        panel.swap_sides_button.connect_toggled(move |button| {
            ctx.overlay.set_sides_swapped(button.is_active());
            tracing::info!(
                "Seitenwechsel: overlay sides {}",
                if button.is_active() {
                    "swapped"
                } else {
                    "normal"
                }
            );
        });

        let ctx = Rc::clone(&context);
        panel.next_game_button.connect_clicked(move |_| {
            Self::run_command(&ctx, |m, revision| match m.next_game() {
                Some(unit) => m.apply(Event::Select { unit }, revision),
                None => Ok(()),
            });
        });

        let ctx = Rc::clone(&context);
        panel
            .players_button
            .connect_clicked(move |_| Self::put_players_on_table(&ctx));
    }

    /// The players typed in for the current game go to the table.
    pub(super) fn put_players_on_table(ctx: &Rc<ServerContext>) {
        let names = |entry: &gtk4::Entry| -> Vec<String> {
            entry
                .text()
                .split('/')
                .map(|n| n.trim().to_owned())
                .collect()
        };
        let home = names(&ctx.score.home_players);
        let away = names(&ctx.score.away_players);
        Self::run_command(ctx, |m, revision| {
            // A Frei Einzel or Doppel is known by its players: they are
            // also the name of the side.
            let frei_players =
                m.competition == Competition::Manual && !matches!(m.format, Format::Race { .. });
            let names = |players: &[String]| {
                players
                    .iter()
                    .map(|p| p.trim())
                    .filter(|p| !p.is_empty())
                    .collect::<Vec<_>>()
                    .join(" / ")
            };
            let (home_name, away_name) = (names(&home), names(&away));
            let slot = m.current_slot(Side::Home);
            m.set_lineup(Side::Home, slot, home, revision)?;
            let slot = m.current_slot(Side::Away);
            m.set_lineup(Side::Away, slot, away, m.revision())?;
            if frei_players {
                m.set_setup(None, Some(home_name), Some(away_name), m.revision())?;
            }
            Ok(())
        });
    }

    fn set_counter(rows: &CounterRows, values: Option<(u16, u16)>, enabled: bool) {
        for widget in &rows.widgets {
            widget.set_sensitive(enabled);
        }
        let text = |v: Option<u16>| v.map_or_else(|| "–".to_owned(), |v| v.to_string());
        rows.home_value.set_text(&text(values.map(|v| v.0)));
        rows.away_value.set_text(&text(values.map(|v| v.1)));
        // Nothing to take back at 0.
        let (home, away) = values.unwrap_or_default();
        rows.home_sub.set_sensitive(enabled && home > 0);
        rows.away_sub.set_sensitive(enabled && away > 0);
    }

    /// Shows the match on the table. Typed players and corrections are only
    /// overwritten when the game changes or the field is not being edited.
    /// `waiting`: the Kickertool table that has no match yet.
    pub(super) fn update_score_panel(
        context: &ServerContext,
        scoreboard: Option<&Scoreboard>,
        waiting: Option<&Waiting>,
    ) {
        let panel = &context.score;

        let Some(sb) = scoreboard else {
            panel.title.set_text(&no_match_title(waiting));
            panel.home_team.set_text("Heim");
            panel.away_team.set_text("Gast");
            Self::set_counter(&panel.goals, None, false);
            Self::set_counter(&panel.sets, None, false);
            Self::set_counter(&panel.timeouts, None, false);
            panel.next_game_button.set_visible(false);
            panel.players_button.set_sensitive(false);
            return;
        };

        let view = ScoreView::of(sb, &context.translations());
        panel.title.set_text(&view.title);
        panel.home_team.set_text(&view.home_team);
        panel.away_team.set_text(&view.away_team);
        panel.home_team.set_visible(view.teams_visible);
        panel.away_team.set_visible(view.teams_visible);
        panel
            .home_players
            .set_placeholder_text(Some(view.players_placeholder));
        panel
            .away_players
            .set_placeholder_text(Some(view.players_placeholder));
        Self::set_counter(&panel.goals, Some(view.goals), view.running);
        Self::set_counter(&panel.sets, view.sets, view.sets_enabled);
        Self::set_counter(&panel.timeouts, Some(view.timeouts), view.running);
        panel.next_game_button.set_visible(view.next_game_visible);
        panel.next_game_button.set_sensitive(view.next_game_enabled);
        panel.players_button.set_sensitive(true);

        // A new game shows its players; within a game, typing is left alone.
        let game = view.game_key;
        let new_game = *panel.shown_game.borrow() != game;
        if new_game {
            *panel.shown_game.borrow_mut() = game;
        }
        let mut shown_players = panel.shown_players.borrow_mut();
        for (i, (entry, players)) in [
            (&panel.home_players, &sb.home.players),
            (&panel.away_players, &sb.away.players),
        ]
        .into_iter()
        .enumerate()
        {
            let names: Vec<_> = players.iter().map(|p| p.display_name()).collect();
            let names = names.join(" / ");
            if new_game || entry.text() == shown_players[i] {
                entry.set_text(&names);
            }
            shown_players[i] = names;
        }
    }
}

fn one_less(side: Side, (home, away): (u16, u16)) -> Option<(u16, u16)> {
    match side {
        Side::Home if home > 0 => Some((home - 1, away)),
        Side::Away if away > 0 => Some((home, away - 1)),
        _ => None,
    }
}
