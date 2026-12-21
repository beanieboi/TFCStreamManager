# TFC StreamManager (Linux)

A Linux desktop application for managing streaming overlays for table football (foosball) tournaments. Integrates with the [Kickertool](https://tournament.io) tournament management system to provide real-time match data for streaming platforms like OBS.

> **Windows:** The [Windows version](https://github.com/beanieboi/TFCStreamManager-Windows) (C#/WPF) is unmaintained.

## Features

- **One match on the table**, from one of three competitions (ADR 0012 in `ideas/tfc-stream-manager`):
  - **Kickertool** - tournament, round, group, discipline, teams and players from the Kickertool API
  - **MTFV** - a Begegnung of the day from mtfv.de; players are entered
  - **Frei** - everything entered by hand
- **Live scores** from the app or the tablet, for every competition: goals, undo, corrections, players

- **OBS** - Connects to OBS on the same computer over its WebSocket server and shows the scene on air, stream and recording. Nothing to set up in the app: port and password come from OBS's own config. In OBS, enable it once under "Werkzeuge" → "WebSocket-Servereinstellungen"
- **Web Server** - Serves customizable HTML overlays (default port 8080)
- **mDNS/Bonjour Discovery** - Automatically advertises the service on your local network as "TFCStreamServer"
- **Secure API Key Storage** - Uses the system keyring (Secret Service)
- **Customizable Templates** - HTML and CSS with `{{placeholders}}`, updated live over SSE
- **Logging** - Everything is logged to a file; the "Debug" window shows its tail live

## Installation (Arch, CachyOS)

Packages are built by CI for every release and served as a pacman repository from the GitHub release `repo`. Once, add it to `/etc/pacman.conf`:

```ini
[tfc]
SigLevel = Optional TrustAll
Server = https://github.com/beanieboi/TFCStreamManager/releases/download/repo
```

then install:

```sh
sudo pacman -Sy tfc-stream-manager
```

The package brings the app's menu entry and icon, and the club's overlays (see [Overlay Templates](#overlay-templates)). Updates come with the system: `sudo pacman -Syu`. A running app keeps its version until it is started again, so update after a match day, not during one. To go back to an earlier version, from pacman's cache or a release:

```sh
sudo pacman -U /var/cache/pacman/pkg/tfc-stream-manager-1.2.0-1-x86_64.pkg.tar.zst
```

The packages are not signed; HTTPS to GitHub is what they rely on.

Other Linux distributions: GTK4 libraries, and the binary from the package (`usr/bin/tfc_stream_manager`) or built from source, see [DEVELOPMENT.md](DEVELOPMENT.md).

## Usage

1. **Start the application.** The web server starts with it; "Erneut versuchen" appears if the port is taken.
2. **Choose what is played** and put a match on the table:
   - **Kickertool**: enter your API key in Settings, then select a tournament and table. With "Standard-Tisch" set in Settings (a table number like `1`, or its name), selecting a tournament that has this table selects the table too; otherwise choose it by hand. Each new match on that table replaces the match. Until the first one is called, the app and the overlay show "Warte auf Spiel", or "Anmeldung läuft" while the tournament is in check-in.
   - **MTFV**: choose the league (from the mtfv.de season overview, which switches to the next season on its own), then one of its Begegnungen, and put it on the table ("Auf den Tisch"). A race league shows "Race bis" and "Tore je Segment" (one set of values for the day, shared with Frei) and its games from mtfv.de, one per segment (D1 D2 E1 D3 E2 D4 D5, read only); a set league shows its games, e.g. "5 Spiele à 2 Sätze: D1 E1 D2 E2 D3".
   - **Frei**: choose Einzel, Doppel or Race and enter the labels; a race also has its team names, "Race bis", "Tore je Segment" and one game per segment: click a game to switch between Doppel and Einzel (numbered in order, D1 D2 E1 …; preset as in MTFV, a setting for the day). The format (sets by hand, or a race to "Race bis") and the overlay template follow the kind. The players of Einzel and Doppel are entered below, with the score, and are also the name of their side. "Auf den Tisch" puts these details on the table: a Frei match of the same kind keeps its score, anything else starts a new one at 0:0. "Neustart" always starts at 0:0.
3. **Score it** below, or from the tablet: "Tore" and "Sätze", each with +1 and −1 per side, and the players of the current game. Sets are always entered by hand, as set rules (overtime in the last set) vary; in a race they are disabled. Kickertool and Frei: "Sätze +1" starts the next set at 0:0. MTFV set leagues: "Sätze +1" ends the set (its goals stay), the game's next set follows, and after the game's sets "Nächstes Spiel" moves on to the next game; "Sätze −1" reopens the set finished last. MTFV races go to "Race bis". "Auszeiten" counts the timeouts per side in the current set (in a race: segment); they start at 0 with every new set. "Seitenwechsel" exchanges the sides on the overlay only (team, players, score, sets and timeouts of A shown as B and the other way round); the server UI and the match stay as they are. Press it again to switch back. "Heim spielt an: Ende A / Ende B" (Tracker panel) says at which table end the home team (Kickertool: the first team) plays; the tracker phone at that end counts home, the other one away, whatever home/away the phones are set to. It is saved and stays until changed.
4. **Add the overlay to OBS** as a Browser Source pointing to `http://localhost:8080`. Always as a URL: a local-file source cannot reach the server.

### OBS Browser Source Settings

- **URL:** `http://localhost:8080` (or your configured port) follows the template on air, which the match on the table decides. `http://localhost:8080/overlay/<name>` always shows that one template, e.g. for a separate source per OBS scene. The tooltip of "Overlay anzeigen" shows the URL of the template on air.
- **Width:** 1920 (recommended)
- **Height:** 1080 (recommended)
- **Custom CSS:** Leave empty or customize as needed

### Old tablet protocol

The current tablet app sends POST requests to `/scores` with JSON:

```json
{
  "teamAScore": 0,
  "teamBScore": 0,
  "teamAName": "Team A",
  "teamBName": "Team B",
  "teamAPlayer": "Player 1",
  "teamBPlayer": "Player 2",
  "eventName": "Tournament Name"
}
```

It is an adapter onto the match on the table: names become the team names and the tournament label, scores a correction, players the lineup of the current game. Without a match it starts a Frei match. It will be removed once the tablet uses the API below.

### Match API

The server owns the match on the table (see the ADRs in `ideas/tfc-stream-manager`). It is persisted to `table_match.json` in the config directory, so a restart resumes a running match.

Every match put on the table and every change of its score is also appended to `match_log/matches-YYYY-MM-DD.jsonl` in the config directory, one JSON object per line with a timestamp and the event (`called`, `restored`, `score`, `finished`, `setup` for names, players, labels or the game, `cleared`). Every line is complete on its own: it has the whole state of the match after the event (key, labels, teams, players, goals, sets, points, game, finished), so a reader never has to look back. `streamcutter plan` turns it into the list of games to cut from the OBS recording.

| Method | Path | |
|--------|------|-|
| `GET` | `/api/mtfv/fixtures?date=YYYY-MM-DD` | Begegnungen on that day (default today) |
| `POST` | `/api/match` | Put a match on the table: an MTFV Begegnung from the season overview `{"veranstaltung_id": 72, "begegnung_id": 3186}`, or a Frei match `{"home": "A", "away": "B", "labels": {"tournament": "Cup"}, "singles": false, "format": {"kind": "sets"}}` (or `{"kind": "race", "target": 42}`) |
| `DELETE` | `/api/match` | Clear the table |
| `GET` | `/api/match` | Setup: teams, rosters, units, lineups, event log |
| `GET` | `/api/scoreboard` | Derived state with its `revision` |
| `GET` | `/api/events` | SSE for the tablet, event `scoreboard` with the current state on connect and on every change (`null` when none) |
| `POST` | `/api/intents` | `{"revision": 3, "type": "goal", "side": "home"}`; also `undo`, `select` (`"unit": n`: set formats only; MTFV: the first set of the next game), `finish`, `correct` (`"home": 4, "away": 2`: goals of the current set, or the race totals), `set_won` (`"side": "home"`: ends the current set; single games start the next at 0:0, MTFV games keep its goals), `correct_sets` (`"home": 1, "away": 1`, single games), `timeout` (`"side": "home"`: counted per set, per segment in a race), `correct_timeouts` (`"home": 1, "away": 0`, the current set) |
| `PUT` | `/api/lineups` | `{"revision": 3, "side": "away", "slot": "D1", "players": ["123", "Max Muster"]}`: roster ids or typed names |
| `PUT` | `/api/setup` | `{"revision": 3, "labels": {"tournament": "Cup", "round": "Finale"}, "home": "A", "away": "B"}`, each optional |
| `PUT` | `/api/format` | `{"revision": 3, "format": {"kind": "race", "target": 10}}`, Kickertool and Frei only |
| `GET` | `/api/overlay` | SSE for the overlay pages (see [Writing a template](#writing-a-template)) |
| `POST` | `/api/trackers` | A tracker phone's report (health and the counters it reads); counters read the same twice in a row go to the match, for the team at the phone's table end |
| `GET` | `/api/trackers` | The latest report per phone with `last_seen_s` |
| `GET` | `/api/debug` | The match, the overlay view, the tracker phones and the latest changes with who made them |
| `POST` | `/api/debug/feedback` | What is really on the table (any JSON object), stored with a snapshot of `/api/debug` in `feedback.jsonl` next to the log. `/debug` is a page for both |

Every change carries the `revision` the client last saw. A stale one is answered with `409` and the current `scoreboard`. Invalid commands are `422`, and no match on the table is `404`.

### Actions (Stream Deck, remote control)

One URL per button, without a body or a revision:

| Method | Path | |
|--------|------|-|
| `POST` | `/api/actions/swap-sides` | "Seitenwechsel", like the button in the app, which follows. Answers `{"sides_swapped": true}` |

```sh
curl -X POST http://tfc-stream-server.local:8080/api/actions/swap-sides
```

Only the computer the app runs on and the network in the settings ("Fernsteuerung", default `192.168.4.0/24`) may use them; others get `403`. This does not apply to the rest of the API.

## Logs

The app logs to `logs/tfc_stream_manager.log` in its data directory (`~/.local/state/TFCStreamManager/` on Linux, `~/Library/Application Support/com.benfritsch.TFCStreamManager/` on macOS) and to the terminal. "Debug" in the toolbar shows the end of the file and follows it, like `tail -f`. Above 5 MB the file is moved to `.log.1` at the next start.

Each line has the time, the launch id of the app start it belongs to (random, 6 hex digits, e.g. `103ff9`; `grep` for it to see one run), a level and the module it comes from:

```
2026-11-15 09:43:46 103ff9  INFO tfc_stream_manager::services::logging: App started: version 1.0.0, launch 103ff9, …
```

The debug window separates the runs with an "App-Start · Launch …" row.

| Level | For |
|---|---|
| `ERROR` | something failed the operator has to know about (server or mDNS not started, settings or the match not saved, Kickertool or MTFV data not loaded) |
| `WARN` | a fallback or a passing failure (a Kickertool poll, an unreadable file replaced by defaults, a skipped overlay, HTTP 4xx) |
| `INFO` | state changes (server, mDNS, competition, the match on the table, polling) |
| `DEBUG` | frequent detail (every HTTP request with status and duration, mDNS announcements per interface, refused commands, `/scores` content) |

The file always gets everything of the app (`DEBUG`) and warnings of its dependencies. `RUST_LOG` only sets the terminal (default `info`).

## Configuration

Settings are stored in `~/.config/TFCStreamManager/`:
- `settings.json` - Application settings
- `translations.toml` - Optional overrides for the overlay names of Kickertool rounds, groups and disciplines, and of MTFV games. The defaults (German) are in [`translations.toml`](translations.toml); copy only the entries you want to change. Read when a table is selected.

| Setting | Default | Description |
|---------|---------|-------------|
| `port` | `8080` | Web server port (1024–65535); an invalid entry in the settings keeps the old one |
| `refresh_interval` | `30` | Kickertool polling interval in seconds (1–300) |
| `default_table` | `""` | "Standard-Tisch": the Kickertool table selected with a tournament that has it, by number (`1`) or name (case ignored); only when exactly one table fits. Empty: none |
| `competition` | `null` | `kickertool`, `mtfv` or `manual` (Frei), as chosen in the toolbar |
| `frei_kind` | `doubles` | The kind of the last Frei match: `singles`, `doubles` or `race` |
| `tracker_home_end` | `A` | The table end the home team plays at ("Heim spielt an") |
| `race_target` | `42` | Goals to win a race; a draw is one goal before it (MTFV) |
| `race_segment` | `6` | Goals per race segment; the segments follow (42 in sixes: 7). `0`: none |
| `race_games` | `DDEDEDD` | Frei races: the game of each segment, `D` (Doppel) or `E` (Einzel); missing segments are Doppel |
| `mtfv_league` | `null` | The MTFV league last chosen |
| `remote_network` | `192.168.4.0/24` | The network that may use the [actions](#actions-stream-deck-remote-control), besides this computer; empty: no other. An invalid entry in the settings keeps the old one |
| `overlay_dir` | `null` | The overlay folder; `null` is `TFC StreamManager/Overlays` in the documents folder |

### Overlay Templates

All templates come from one folder, the overlay folder: `~/Dokumente/TFC StreamManager/Overlays` (the documents folder of the desktop, `~/Documents` in English) unless another one is chosen in the settings ("Overlay-Ordner", "Wählen…"). The app has no templates built in. An empty folder means no overlay.

The club's templates are kept in [`overlays/`](overlays) in this repository (Turnier Einzel, Turnier Doppel, MTFV Race 42, MTFV Sätze). The pacman package installs them to `/usr/share/tfc-stream-manager/overlays`: choose that folder once in the settings, and every `pacman -Syu` updates them. Do not edit them there, the next update overwrites it; for your own templates use a folder of your own. To work on the club's, choose `overlays/` in the checkout.

Every request reads the folder again, so an edited, added or removed file is used right away. The server also checks the folder every second and tells open overlay pages (OBS included) to reload when a file changed. Pages also reload when they reconnect to an app with other templates or another `overlay.js`, e.g. after an update. A template describes itself in its `<head>`:

```html
<meta name="tfc:name" content="Team">
<meta name="tfc:sources" content="kickertool manual">
```

`tfc:name` names it in the app (default: the file name). `tfc:sources` lists the competitions it fits: `kickertool`, `mtfv`, `manual` (Frei). Without it, it fits all.

`<meta name="tfc:format" content="race">` (or `sets`) says which format a template is for. A Kickertool match takes the format of the template on air: a race template turns it into a race to the "Race bis" target, and the Sätze input is disabled; a set template turns it back. MTFV formats come from the league, Frei formats from the kind.

`<meta name="tfc:players" content="singles">` (or `doubles`) says who a template is for. The template follows the match on the table: for Kickertool and Frei by its players per side (Kickertool sends them with each match; Frei has "Einzel"), for MTFV by the league's format. Of the templates that fit (`kickertool:singles`, `kickertool:doubles`, `manual:singles`, `manual:doubles`, `manual:race`, `mtfv:race`, `mtfv:sets`), the first by file name that declares the most of it is on air; without a match, the chosen competition decides. There is no choice by hand: to change what is on air, change the templates.

#### Writing a template

A template is HTML and CSS, without a script of its own. The server adds `/overlay.js` ([`assets/overlay.js`](assets/overlay.js), part of the app) to every overlay page. It subscribes to `/api/overlay` (SSE: event `overlay` with the view of the match on the table, `null` when there is none, only labels and the state `waiting` or `check-in` while Kickertool has not called one) and fills every `{{placeholder}}` in text and attributes, as text. A missing value is empty.

| Placeholders | Filled by |
|---|---|
| `{{tournamentName}}`, `{{table}}`, `{{roundName}}`, `{{groupName}}`, `{{disciplineName}}` | labels, where known |
| `{{bestOf}}` (e.g. `3`) | Kickertool: from the sets needed to win in the match's group; empty for a single set, draws, or differing configurations |
| `{{matchball}}` (`Matchball`), `{{setball}}` (`Satzball`) | Kickertool: the next goal can win the match, or else the current set. Sets to 5; the deciding set needs a two-goal lead, up to 8. Sets count crosswise, as the templates show them. Neither for a single set |
| `{{teamA}}`, `{{teamB}}`, `{{teamAPlayer}}`, `{{teamBPlayer}}` (players joined with ` / `), `{{teamAPlayer1}}`, `{{teamAPlayer2}}`, `{{teamBPlayer1}}`, `{{teamBPlayer2}}`, `{{scoreA}}`, `{{scoreB}}`, `{{setsA}}`, `{{setsB}}`, `{{timeoutsA}}`, `{{timeoutsB}}` (timeouts in the current set), `{{state}}` (`running`, `finished`, `waiting`, `check-in`), `{{winner}}` | always |
| `{{matchPointsA}}`, `{{matchPointsB}}`, `{{unitNumber}}`, `{{unitCount}}`, `{{setNumber}}`, `{{setsInGame}}` | games and sets |
| `{{raceTarget}}`, `{{segmentNumber}}`, `{{segmentCount}}` | a race; segments only with goals per segment set |
| `{{slotA}}`, `{{slotB}}`, `{{gameName}}` | matches of several games (MTFV, Frei races): the current game, e.g. `D1`, "Einzel 1" (named by `[disciplines]` in `translations.toml`) |
| `{{started}}` | not filled yet |

Values are names and numbers; words like "Abschnitt" belong in the template. The script sets classes to style with:

| Class | On | When |
|---|---|---|
| `tfc-empty` | element | all placeholders inside it are empty |
| `tfc-changed` | element | its value just changed (600 ms), e.g. for a score animation |
| `tfc-idle` | `body` | no match on air |
| `tfc-waiting` | `body` | together with `tfc-idle`: a Kickertool table is selected, but no match has been called to it yet. `{{tournamentName}}` and `{{table}}` are filled, e.g. for a "Warte auf Spiel" board |
| `tfc-check-in` | `body` | together with `tfc-waiting`: the tournament is still in check-in |
| `tfc-source-<competition>`, `tfc-format-race` / `tfc-format-sets` | `body` | while a match is on the table |

Pages at `/` reload when another template is selected. The Frei form disables the fields whose placeholder the template for Frei does not use.

## Backup and restore

Settings → "Sicherung erstellen" writes `TFC-Backup-<date>-<time>.tar.gz` to the folder set under "Sicherungen" (default `~/Dokumente/TFC StreamManager/Backups`, e.g. a USB stick instead). It holds:

| Folder in the archive | What |
|---|---|
| `tfc/` | `settings.json`, `translations.toml`, `table_match.json`, `match_log/` |
| `overlays/` | the overlay folder, unless it is the package's |
| `obs/` | OBS's `global.ini`/`user.ini`, every scene collection (`basic/scenes/*.json`) and profile (`basic/profiles/`), without the stream key (`service.json`) and the WebSocket password |
| `media/` | local files OBS sources use (images, videos, slideshows), by their absolute path; above 500 MB they are only listed |
| `MANIFEST.txt` | version, date, home folder, what was skipped |

OBS is found in `~/.config/obs-studio`, else in the Flatpak's `~/.var/app/com.obsproject.Studio/config/obs-studio`. Without OBS the backup has the app only.

OBS in short: a *scene collection* is the scenes and their sources (the browser sources pointing at this app, cameras, images); a *profile* is the output (resolution, encoder, bitrate, recording path, streaming service and key). Both are switched in OBS's menus; the backup takes all of them.

"Wiederherstellen…" picks a backup; OBS has to be closed. The app restarts and, before it reads anything, backs up the current state (`…-vor-Wiederherstellung.tar.gz`), then replaces settings, the match, the match log and the OBS files, and adds the overlays and media files (files only on this computer stay). A backup from another computer works too: its home folder is replaced by this one in paths and in OBS's files. Enter the Kickertool API key and the stream key again on a new computer.

## Moving commits to another computer (netcat)

For when the streaming computer cannot push to GitHub: send the commits as a patch over the local network to a computer that can, push from there, then pull here.

The **sender** is the computer with the new commits, the **receiver** the one that pushes. Below, `<sender-ip>` is the sender's address (`ip -4 -br addr`) and `9999` the port.

1. **Sender:** commit everything, then check which commit the receiver is at (`git log --oneline -1` there) and what will be sent:

   ```sh
   git status --short                      # empty: everything committed
   git log --oneline <receiver-commit>..HEAD
   ```

2. **Sender:** open the port for the receiver only (ufw is on and blocks incoming connections):

   ```sh
   sudo ufw allow from <receiver-ip> to any port 9999 proto tcp
   ```

3. **Sender:** write the patch, note its checksum, and serve it once:

   ```sh
   git format-patch --stdout <receiver-commit>..HEAD > /tmp/tfc.patch
   sha256sum /tmp/tfc.patch
   nc -v -N -l 9999 < /tmp/tfc.patch       # waits, sends, exits
   ```

4. **Receiver:** fetch it, compare the checksum, apply and push:

   ```sh
   nc <sender-ip> 9999 > tfc.patch         # Ctrl+C if it does not exit by itself
   sha256sum tfc.patch                     # macOS: shasum -a 256 tfc.patch
   git am tfc.patch
   git log --oneline -4                    # the new commits on top
   git push
   rm tfc.patch
   ```

   If `git am` fails: `git am --abort`, and check that the receiver is clean and at `<receiver-commit>`.

5. **Sender:** close the port, then pull. The pushed commits have other hashes but the same changes; `--rebase` drops the local copies instead of merging:

   ```sh
   sudo ufw status numbered                # the 9999 rule, and its (v6) twin if listed
   sudo ufw delete <number>                # list again before deleting the next one
   git pull --rebase
   git status -sb                          # "## main...origin/main", nothing ahead or behind
   ```

If the receiver cannot connect, nothing reaches `nc -l` on the sender: the port is not open (step 2) or the address is wrong. The reverse direction (`nc -l 9999 > tfc.patch` on the receiver, `nc -N <receiver-ip> 9999 < /tmp/tfc.patch` on the sender) avoids the firewall step here, if the receiver accepts connections. The patch travels unencrypted, to whoever connects first.

## License

MIT License - see [LICENSE](LICENSE) for details.

## Related Projects

- [TFCStreamManager (Windows)](https://github.com/beanieboi/TFCStreamManager-Windows) - Windows version built with C#/WPF (unmaintained)
- [Kickertool](https://tournament.io) - Tournament management platform
