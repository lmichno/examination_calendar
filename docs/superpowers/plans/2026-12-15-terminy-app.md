# Terminy (aplikacja) — plan implementacji

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Jedna binarka Rust `terminy`, która serwuje publiczny terminarz (lista + siatka miesiąca + kanał iCal), synchronizuje Google Calendar i ma CLI `admin` do własnych danych w SQLite. Do tego obraz w GHCR i wydania tagami `v*`.

**Architecture:** `serve` = axum + zadanie tokio synchronizujące iCal co 5 min do SQLite. Każde żądanie czyta z bazy, scala terminy z Google z własnymi danymi (`agenda`) i renderuje szablony askama. `admin` to osobny proces na tej samej bazie (WAL). HTTP nie ma żadnej ścieżki zapisu.

**Tech Stack:** Rust stable (edition 2024), axum, tokio, askama, rusqlite (`bundled`, `backup`), chrono + chrono-tz, `icalendar` (parser) + `rrule`, reqwest (rustls), clap (derive), serde/serde_json, tracing + tracing-subscriber (json), tower-http, anyhow/thiserror. Testy: `tower::ServiceExt::oneshot`, `wiremock`. Wersje: aktualne stabilne w chwili `cargo add`, przypięte w `Cargo.lock`.

**Spec:** `docs/superpowers/specs/2026-12-15-terminy-design.md`

## Global Constraints

- Strefa prezentacji: `Europe/Warsaw`; w bazie wszystko w UTC (`DateTime<Utc>` jako RFC3339 TEXT).
- Termin całodniowy: `starts_at` = północ lokalnego dnia (Warsaw) w UTC, `all_day = true`; `ends_at` wyłączne (jak w iCal).
- Zmienne env: `ICS_URL` (wymagany tylko dla `serve` i `admin sync`), `DATABASE_PATH`=`/data/terminy.db`, `PORT`=`8080`, `SYNC_INTERVAL`=`300` (s), `PUBLIC_URL`=`https://terminy.pamelo.pl`, `TZ_NAME`=`Europe/Warsaw`, `SITE_TITLE`=`Terminy`.
- Okno rozwijania `RRULE`: od `now − 365 dni` do `now + 365 dni`.
- Ostrzeżenie o nieaktualności: ostatni sukces synchronizacji ponad 1 h temu.
- Cookie widoku: `view` ∈ {`list`,`month`}, `Max-Age=31536000`, `Path=/`, `SameSite=Lax`.
- Domyślny widok bez cookie: oba w HTML; CSS `@media (min-width: 900px)` pokazuje siatkę, poniżej listę.
- `Cache-Control`: `/` → `max-age=60`; `/static/*` → `public, max-age=31536000, immutable`.
- Nagłówki na każdej odpowiedzi: `Content-Security-Policy: default-src 'self'; style-src 'self'; img-src 'self'; script-src 'none'; frame-ancestors 'none'`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`.
- Metody inne niż GET/HEAD → 405.
- HTML+CSS strony głównej < 50 KB (bez kompresji) przy 100 terminach.
- Teksty UI po polsku; skróty dni `pn wt śr cz pt sb nd`; nazwy miesięcy w nagłówku siatki w mianowniku z wielkiej litery („Styczeń 2027”), w grupach listy małą („styczeń 2027”).
- Odliczanie: `dziś`, `jutro`, `za N dni` (N ≥ 2, dni kalendarzowe w Warsaw).
- Obraz: `ghcr.io/lmichno/terminy`, tagi: pełny SHA commita (to wdraża skrypt deployu) i `vX.Y.Z`. *(Odstępstwo od specu `sha-<commit>`: skrypt deployu w vps-iac waliduje `IMAGE_TAG` jako 40-znakowy SHA.)*
- Binarka w obrazie: `/usr/local/bin/terminy`; `ENTRYPOINT ["terminy"]`, `CMD ["serve"]`; użytkownik `65532` (distroless nonroot).
- Commity po angielsku, bez linii Co-Authored-By i bez „Generated with Claude Code”. Push i zmiany ustawień repo na GitHubie tylko po zgodzie Łukasza.
- Lokalnie brak Rusta i Dockera: cargo uruchamiamy w WSL (`wsl -d Ubuntu-26.04`), build obrazu weryfikuje CI.

## Review Focus

1. **Strefy czasowe z Google:** `DTSTART` z `Z`, z `TZID=Europe/Warsaw`, `VALUE=DATE`, plus termin w dniu zmiany czasu (2027-03-28). Godzina na stronie ma się zgadzać z Google. Testy: Task 3, `parses_tzid_utc_and_date_forms` i `dst_boundary_keeps_local_hour`.
2. **Google zwraca śmieci** (strona HTML, 500, timeout, ucięty plik): stare dane zostają, a błąd jest zapisany. Testy: Task 4, `html_response_keeps_old_events` i `server_error_keeps_old_events`.
3. **Wstrzyknięcie HTML** w tytule z Google lub w dopisku (`<script>`, `\,`, `\n` z iCal): poprawne odeskejpowanie iCal i escapowanie w HTML. Testy: Task 3, `unescapes_ical_text`; Task 7, `escapes_html_in_titles_and_notes`.
4. **Termin wielodniowy lub przez północ:** w siatce pojawia się w każdym dniu, w liście raz. Testy: Task 5, `multi_day_entry_appears_on_each_day`.
5. **Zapis z CLI w trakcie sync i odczytu serwera:** brak błędu „database is locked”. Test: Task 2, `concurrent_writer_does_not_lock_reader` (dwa połączenia do pliku, WAL, `busy_timeout` 5 s).

---

## Struktura plików

```
Cargo.toml, Cargo.lock, rust-toolchain.toml, .gitignore, LICENSE (MIT), README.md, SECURITY.md, CLAUDE.md
.github/workflows/ci.yml, .github/workflows/release.yml, .github/dependabot.yml
Dockerfile, .dockerignore
src/main.rs        — clap: serve | admin | healthcheck; logowanie
src/config.rs      — Config::from_env
src/model.rs       — typy domenowe
src/store.rs       — Db: połączenie, migracje, CRUD, backup
src/ics_import.rs  — parse_feed (iCal → GoogleEvent, RRULE, strefy)
src/sync.rs        — Syncer: pobieranie warunkowe, zapis, pętla
src/agenda.rs      — merge, sieroty, ogłoszenia aktywne, ListView, MonthGrid, countdown
src/ics_export.rs  — render_feed
src/web.rs         — router, handlery, nagłówki, metryki
src/admin.rs       — komendy CLI
templates/base.html, templates/index.html, templates/_list.html, templates/_month.html
static/style.css
tests/fixtures/google.ics  — syntetyczny kanał w kształcie prawdziwego (patrz Task 3)
```

---

### Task 1: Szkielet repo, toolchain i CI

**Files:**
- Create: `Cargo.toml`, `rust-toolchain.toml`, `src/main.rs`, `.gitignore`, `LICENSE`, `README.md`, `SECURITY.md`, `.github/workflows/ci.yml`, `.github/dependabot.yml`

**Interfaces:**
- Produces: crate `terminy` (bin + `src/lib.rs` z `pub mod` dla każdego modułu, żeby testy integracyjne miały dostęp); job CI o nazwie `ci` (nazwa checku wymagana w rulesecie, Task 9).

- [ ] **Step 1: Zainstaluj toolchain w WSL** — `wsl -d Ubuntu-26.04 -- bash -lc 'curl --proto =https --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y && source ~/.cargo/env && cargo --version'`. Oczekiwane: wersja cargo. (Instalator z oficjalnego źródła rustup.)
- [ ] **Step 2: Utwórz gałąź** `feat/initial-app` od lokalnego `main` (zawiera commit ze specem).
- [ ] **Step 3: `cargo init --name terminy`**, `rust-toolchain.toml` z kanałem `stable` i komponentami `rustfmt`, `clippy`; edition 2024; `[profile.release]` z `lto = true`, `strip = true`, `codegen-units = 1`.
- [ ] **Step 4: Dodaj test dymny** `tests/smoke.rs::binary_prints_help` — uruchamia `env!("CARGO_BIN_EXE_terminy") --help`, asercja: kod 0 i stdout zawiera `serve` i `admin`. Uruchom: FAIL (brak podkomend).
- [ ] **Step 5: Zaimplementuj w `src/main.rs`** szkielet clap: `enum Command { Serve, Admin(admin::AdminArgs), Healthcheck }` (na razie `AdminArgs` pusty, handlery `todo!()` niewywoływane w teście). Test: PASS.
- [ ] **Step 6: `ci.yml`** — trigger `push` na `main` i `pull_request`; `permissions: contents: read`; job `ci` na `ubuntu-latest`: checkout, toolchain, `Swatinem/rust-cache`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --locked`, potem `docker/build-push-action` z `push: false` (Dockerfile pojawi się w Task 9; do tego czasu ten krok warunkowy `if: hashFiles('Dockerfile') != ''`). Wszystkie akcje przypięte do pełnego SHA z komentarzem wersji.
- [ ] **Step 7: `dependabot.yml`** — ekosystemy `cargo` i `github-actions`, `weekly`. `SECURITY.md`: zgłoszenia przez GitHub private vulnerability reporting. `LICENSE` MIT (Łukasz Michno — sprawdź imię/nazwisko w `git config user.name`/profilu, nie zgaduj; w razie wątpliwości „lmichno”).
- [ ] **Step 8: Weryfikacja** — w WSL: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`. Oczekiwane: wszystko zielone.
- [ ] **Step 9: Commit** `chore: scaffold crate, CI and repo hygiene`.

---

### Task 2: Konfiguracja, model i magazyn SQLite

**Files:**
- Create: `src/config.rs`, `src/model.rs`, `src/store.rs`
- Test: `src/store.rs` (moduł `#[cfg(test)]`), `src/config.rs` (testy jednostkowe)

**Interfaces:**
- Produces:
  ```rust
  // config.rs
  pub struct Config { pub ics_url: Option<String>, pub database_path: PathBuf, pub port: u16,
      pub sync_interval: Duration, pub public_url: String, pub tz: chrono_tz::Tz, pub site_title: String }
  impl Config { pub fn from_env() -> anyhow::Result<Config>; pub fn from_map(m: &HashMap<String,String>) -> anyhow::Result<Config> }

  // model.rs (wszystkie: Debug, Clone, PartialEq, Serialize)
  pub struct GoogleEvent { pub uid: String, pub recurrence_id: Option<String>, pub title: String,
      pub starts_at: DateTime<Utc>, pub ends_at: Option<DateTime<Utc>>, pub all_day: bool,
      pub location: Option<String>, pub description: Option<String> }
  pub struct NewExtraEvent { pub title: String, pub starts_at: DateTime<Utc>, pub ends_at: Option<DateTime<Utc>>,
      pub all_day: bool, pub location: Option<String>, pub description: Option<String> }
  pub struct ExtraEvent { pub id: i64, #[serde(flatten)] pub data: NewExtraEvent }
  pub struct Note { pub id: i64, pub google_uid: String, pub text: String }
  pub enum Level { Info, Warning }            // serde lowercase; TEXT 'info'|'warning'
  pub struct NewAnnouncement { pub text: String, pub level: Level, pub starts_at: Option<DateTime<Utc>>, pub ends_at: Option<DateTime<Utc>> }
  pub struct Announcement { pub id: i64, #[serde(flatten)] pub data: NewAnnouncement }
  pub struct Link { pub id: i64, pub label: String, pub url: String, pub position: i64 }
  pub struct SyncState { pub etag: Option<String>, pub last_modified: Option<String>,
      pub last_success_at: Option<DateTime<Utc>>, pub last_error: Option<String>, pub last_error_at: Option<DateTime<Utc>> }

  // store.rs
  #[derive(thiserror::Error, Debug)] pub enum StoreError { #[error("{0} {1} nie istnieje")] NotFound(&'static str, i64), #[error(transparent)] Sqlite(#[from] rusqlite::Error) }
  pub type Result<T> = std::result::Result<T, StoreError>;
  pub struct Db { conn: rusqlite::Connection }
  pub type SharedDb = Arc<std::sync::Mutex<Db>>;
  impl Db {
      pub fn open(path: &Path) -> Result<Db>;          // WAL, foreign_keys=ON, busy_timeout=5000, migrate()
      pub fn open_in_memory() -> Result<Db>;
      pub fn replace_google_events(&mut self, events: &[GoogleEvent], raw_ics: &str, etag: Option<&str>, last_modified: Option<&str>, at: DateTime<Utc>) -> Result<()>;
      pub fn record_sync_not_modified(&self, at: DateTime<Utc>) -> Result<()>;   // ustawia last_success_at
      pub fn record_sync_error(&self, err: &str, at: DateTime<Utc>) -> Result<()>;
      pub fn sync_state(&self) -> Result<SyncState>;
      pub fn google_events(&self) -> Result<Vec<GoogleEvent>>;
      pub fn add_extra_event(&self, e: &NewExtraEvent) -> Result<i64>;
      pub fn update_extra_event(&self, id: i64, e: &NewExtraEvent) -> Result<()>;
      pub fn delete_extra_event(&self, id: i64) -> Result<()>;
      pub fn extra_events(&self) -> Result<Vec<ExtraEvent>>;
      pub fn add_note(&self, google_uid: &str, text: &str) -> Result<i64>;
      pub fn update_note(&self, id: i64, text: &str) -> Result<()>;
      pub fn delete_note(&self, id: i64) -> Result<()>;
      pub fn notes(&self) -> Result<Vec<Note>>;
      pub fn add_announcement(&self, a: &NewAnnouncement) -> Result<i64>;
      pub fn update_announcement(&self, id: i64, a: &NewAnnouncement) -> Result<()>;
      pub fn delete_announcement(&self, id: i64) -> Result<()>;
      pub fn announcements(&self) -> Result<Vec<Announcement>>;
      pub fn add_link(&self, label: &str, url: &str, position: i64) -> Result<i64>;
      pub fn update_link(&self, id: i64, label: &str, url: &str, position: i64) -> Result<()>;
      pub fn delete_link(&self, id: i64) -> Result<()>;
      pub fn links(&self) -> Result<Vec<Link>>;          // ORDER BY position, id
      pub fn backup_to(&self, dest: &Path) -> Result<()>; // rusqlite::backup, nadpisuje dest
  }
  ```
  Tabele dokładnie jak spec 5.3; `sync_state` z jednym wierszem `id = 1` wstawianym w migracji. Migracje: tablica SQL-i indeksowana `PRAGMA user_version`.

- [ ] **Step 1: Testy configu** — `from_map_applies_defaults` (pusta mapa → port 8080, interval 300 s, `/data/terminy.db`, tz Warsaw, `ics_url == None`), `from_map_rejects_bad_port` (`PORT=abc` → Err), `from_map_rejects_unknown_tz`. FAIL.
- [ ] **Step 2: Implementuj `Config`**. PASS.
- [ ] **Step 3: Testy magazynu** (na `open_in_memory`, chyba że opisano inaczej):
  - `migrations_are_idempotent` — `open` dwa razy na tym samym pliku w `tempfile::TempDir`, `user_version` bez zmian, brak błędu.
  - `replace_google_events_replaces_whole_set` — wstaw 2, potem 1 → `google_events().len() == 1`; `sync_state().last_success_at == Some(at)`, `etag` zapisany.
  - `sync_error_keeps_events` — po `record_sync_error` zdarzenia i `last_success_at` bez zmian, `last_error == Some(..)`.
  - `extra_event_crud_roundtrip` — add → lista ma 1 z tymi samymi polami; update zmienia tytuł; delete → pusto.
  - `update_missing_returns_not_found` — `update_note(999, "x")` → `StoreError::NotFound("dopisek", 999)` (nazwy encji: `termin`, `dopisek`, `ogłoszenie`, `link`).
  - `links_are_ordered_by_position_then_id`.
  - `backup_produces_readable_copy` — plik w TempDir, `backup_to`, `Db::open(kopia).extra_events()` zwraca te same dane.
  - `concurrent_writer_does_not_lock_reader` — dwa `Db::open` na tym samym pliku; wątek A w pętli 200× `add_extra_event`, wątek B 200× `extra_events()`; oba bez błędu.
  FAIL.
- [ ] **Step 4: Implementuj `model.rs` i `store.rs`**. PASS.
- [ ] **Step 5: `cargo clippy -- -D warnings`** czysto.
- [ ] **Step 6: Commit** `feat: config, domain model and sqlite store`.

---

### Task 3: Import iCal z Google

**Files:**
- Create: `src/ics_import.rs`, `tests/fixtures/google.ics`
- Test: `src/ics_import.rs` (`#[cfg(test)]`)

**Interfaces:**
- Consumes: `model::GoogleEvent`.
- Produces:
  ```rust
  #[derive(thiserror::Error, Debug)] pub enum ImportError { #[error("to nie jest plik iCalendar")] NotCalendar, #[error("błąd parsowania: {0}")] Parse(String) }
  pub fn parse_feed(ics: &str, now: DateTime<Utc>) -> Result<Vec<GoogleEvent>, ImportError>;
  ```
  Wystąpienia `RRULE` dostają `recurrence_id = Some(<starts_at RFC3339>)`; zwykłe `None`. Wystąpienia nadpisane przez `RECURRENCE-ID` zastępują rozwinięte; `EXDATE` je usuwa. Zdarzenia `STATUS:CANCELLED` pomijane. Wynik posortowany po `starts_at`.

- [ ] **Step 1: Fixture** — `tests/fixtures/google.ics` w kształcie prawdziwego kanału (nagłówki `X-WR-CALNAME:Terminy egzaminów`, `X-WR-TIMEZONE:Europe/Warsaw`, `VTIMEZONE` Europe/Warsaw jak eksportuje Google) z syntetycznymi zdarzeniami: (a) `DTSTART:20270112T090000Z`, tytuł `Analiza 1\, sala 122 - B4`; (b) `DTSTART;TZID=Europe/Warsaw:20270328T100000` (dzień zmiany czasu); (c) `DTSTART;VALUE=DATE:20270201` / `DTEND;VALUE=DATE:20270203`; (d) cykliczne `RRULE:FREQ=WEEKLY;COUNT=3` z `EXDATE` drugiego wystąpienia; (e) `STATUS:CANCELLED`; (f) tytuł `<script>alert(1)</script>` i `DESCRIPTION` z `\n`; (g) zdarzenie sprzed 2 lat (poza oknem). Nie kopiuj prawdziwych terminów studentów.
- [ ] **Step 2: Testy** (`now = 2027-01-10T12:00:00Z`):
  - `rejects_non_calendar` — `"<html>"` → `ImportError::NotCalendar`.
  - `parses_tzid_utc_and_date_forms` — (a) `starts_at == 2027-01-12T09:00:00Z`; (c) `all_day`, `starts_at == 2027-01-31T23:00:00Z` (północ Warsaw), `ends_at == 2027-02-02T23:00:00Z`.
  - `dst_boundary_keeps_local_hour` — (b) po konwersji na Warsaw godzina == 10:00 (`starts_at == 2027-03-28T08:00:00Z`).
  - `unescapes_ical_text` — (a) tytuł `Analiza 1, sala 122 - B4`; (f) opis zawiera prawdziwy `\n`, tytuł bez zmian (`<script>…` — escapowanie to rola widoku).
  - `expands_rrule_and_honours_exdate` — (d) daje 2 wystąpienia, każde z `recurrence_id.is_some()`.
  - `skips_cancelled_and_out_of_window` — brak (e) i (g).
  - `result_is_sorted_by_start`.
  FAIL.
- [ ] **Step 3: Implementuj `parse_feed`** — parser crate'u `icalendar` (feature `parser`) do komponentów i właściwości; konwersja `TZID` przez `chrono-tz` (nazwa `TZID` → `Tz::from_str`, brak/nieznana → `TZ_NAME`); rozwijanie przez crate `rrule` (`RRuleSet` z `DTSTART`+`RRULE`+`EXDATE`, `.after(now-365d).before(now+365d)`). Jeśli crate `icalendar` nie odeskejpowuje tekstu, odeskejpuj `\\`, `\,`, `\;`, `\n`/`\N` ręcznie.
- [ ] **Step 4: Testy** PASS, clippy czysto.
- [ ] **Step 5: Commit** `feat: import google calendar feed`.

---

### Task 4: Synchronizacja

**Files:**
- Create: `src/sync.rs`
- Test: `tests/sync.rs` (z `wiremock`)

**Interfaces:**
- Consumes: `store::{Db, SharedDb}`, `ics_import::parse_feed`.
- Produces:
  ```rust
  #[derive(Default)] pub struct Metrics { pub sync_errors_total: AtomicU64 }
  pub enum SyncOutcome { Updated { events: usize }, NotModified }
  pub struct Syncer { client: reqwest::Client, url: String, db: SharedDb, metrics: Arc<Metrics> }
  impl Syncer {
      pub fn new(url: String, db: SharedDb, metrics: Arc<Metrics>) -> Syncer;   // timeout 20 s, user-agent "terminy/<CARGO_PKG_VERSION>"
      pub async fn sync_once(&self, now: DateTime<Utc>) -> anyhow::Result<SyncOutcome>;
      pub async fn run(self, interval: Duration);   // sync od razu, potem co interval; błąd → tracing::warn + metryka, pętla trwa
  }
  ```
  `sync_once`: wysyła `If-None-Match`/`If-Modified-Since` z `sync_state`; 304 → `record_sync_not_modified`; 200 → `parse_feed` → `replace_google_events` z nowym `ETag`/`Last-Modified`; każdy błąd (sieć, status ≠ 200/304, `ImportError`) → `record_sync_error` + `sync_errors_total += 1` + zwrot `Err`. Blokada `SharedDb` tylko na czas operacji na bazie, nigdy przez `await` HTTP.

- [ ] **Step 1: Testy** (`wiremock::MockServer`, baza w pamięci):
  - `first_sync_stores_events_and_etag` — 200 z fixture i `ETag: "v1"` → `Updated{events: N}`, `sync_state().etag == Some("\"v1\"")`.
  - `sends_conditional_headers_and_handles_304` — drugi request ma `If-None-Match: "v1"`; mock 304 → `NotModified`, `last_success_at` zaktualizowany, zdarzenia bez zmian.
  - `html_response_keeps_old_events` — po udanym sync mock 200 `<html>` → `Err`, liczba zdarzeń bez zmian, `last_error.is_some()`, `sync_errors_total == 1`.
  - `server_error_keeps_old_events` — 500 → jak wyżej.
  FAIL.
- [ ] **Step 2: Implementuj `Syncer`**. PASS.
- [ ] **Step 3: Commit** `feat: periodic conditional sync from google`.

---

### Task 5: Agenda (scalanie, lista, siatka)

**Files:**
- Create: `src/agenda.rs`
- Test: `src/agenda.rs` (`#[cfg(test)]`)

**Interfaces:**
- Consumes: typy z `model`.
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq, Serialize)] pub enum Source { Google, Extra }
  #[derive(Debug, Clone, PartialEq, Serialize)]
  pub struct Entry { pub source: Source, pub key: String,       // Google: uid (+ "#"+recurrence_id), Extra: "extra-{id}"
      pub title: String, pub starts_at: DateTime<Utc>, pub ends_at: Option<DateTime<Utc>>, pub all_day: bool,
      pub location: Option<String>, pub description: Option<String>, pub notes: Vec<String> }
  pub fn merge(google: &[GoogleEvent], extras: &[ExtraEvent], notes: &[Note]) -> Vec<Entry>;   // sort po starts_at, potem title
  pub fn orphan_notes<'a>(notes: &'a [Note], google: &[GoogleEvent]) -> Vec<&'a Note>;
  pub fn active_announcements(all: &[Announcement], now: DateTime<Utc>) -> Vec<Announcement>; // starts_at<=now (lub None) && now<ends_at (lub None)
  pub fn countdown(start: DateTime<Utc>, now: DateTime<Utc>, tz: Tz) -> Option<String>;        // None dla przeszłości
  pub struct Group { pub label: String, pub entries: Vec<Entry> }
  pub struct ListView { pub upcoming: Vec<Group>, pub past: Vec<Entry> }                       // past: najnowsze pierwsze
  pub fn list_view(entries: &[Entry], now: DateTime<Utc>, tz: Tz) -> ListView;
  pub struct Day { pub date: NaiveDate, pub in_month: bool, pub today: bool, pub entries: Vec<Entry> }
  pub struct MonthGrid { pub year: i32, pub month: u32, pub title: String, pub prev: String, pub next: String, pub weeks: Vec<[Day; 7]> } // prev/next = "YYYY-MM"
  pub fn month_grid(entries: &[Entry], year: i32, month: u32, now: DateTime<Utc>, tz: Tz) -> MonthGrid;
  ```
  Reguły: termin jest „nadchodzący”, jeśli jego koniec (`ends_at`, a bez niego `starts_at` + 1 h, dla całodniowych koniec dnia) jest po `now`. Grupy: „Ten tydzień” (do niedzieli bieżącego tygodnia ISO), „Przyszły tydzień”, potem po miesiącach („styczeń 2027”); puste grupy pomijane. Siatka: tygodnie od poniedziałku, pełne tygodnie obejmujące miesiąc; termin trafia do każdego dnia, który przecina (całodniowe: `ends_at` wyłączne).

- [ ] **Step 1: Testy** (`tz = Europe/Warsaw`, `now = 2027-01-10T12:00:00Z`, niedziela):
  - `merge_attaches_notes_to_all_occurrences` — dopisek z `google_uid = "u1"` trafia do obu wystąpień `u1`.
  - `orphan_notes_detects_missing_uid`.
  - `active_announcements_respects_window` — przyszłe, wygasłe i bez dat (aktywne).
  - `countdown_labels` — ten sam dzień → `dziś`; 2027-01-11 08:00 → `jutro`; 2027-01-13 → `za 3 dni`; wczoraj → `None`; 2027-01-10T23:30Z (już 11 stycznia w Warsaw) → `jutro`.
  - `list_groups_by_week_then_month` — terminy 11.01, 18.01, 03.02 (now = niedziela 10.01, więc „Ten tydzień” jest pusty i pominięty) → etykiety `["Przyszły tydzień", "styczeń 2027", "luty 2027"]`.
  - `past_entries_are_newest_first`.
  - `month_grid_starts_on_monday_and_marks_today` — styczeń 2027: pierwszy dzień siatki 2026-12-28, `weeks.len() == 5`, dokładnie jeden `today` (2027-01-10), `title == "Styczeń 2027"`, `prev == "2026-12"`, `next == "2027-02"`.
  - `multi_day_entry_appears_on_each_day` — całodniowe 01.02–03.02 (wyłącznie) jest w dniach 1 i 2, nie w 3; termin 23:00–01:00 Warsaw jest w obu dniach.
  FAIL.
- [ ] **Step 2: Implementuj**. PASS.
- [ ] **Step 3: Commit** `feat: agenda merge, list and month views`.

---

### Task 6: Eksport połączonego kanału iCal

**Files:**
- Create: `src/ics_export.rs`
- Test: w module

**Interfaces:**
- Consumes: `agenda::Entry`.
- Produces: `pub fn render_feed(entries: &[Entry], cal_name: &str, host: &str, now: DateTime<Utc>) -> String;` — `UID` Google bez zmian (dla wystąpień `uid` + `RECURRENCE-ID`), dodatkowe `extra-{id}@{host}`; dopiski dopisane do `DESCRIPTION` jako `\n\nDopisek: <tekst>` (każdy osobno); całodniowe jako `VALUE=DATE`; `DTSTAMP = now`; `X-WR-CALNAME = cal_name`; CRLF; zawijanie linii > 75 oktetów; escapowanie `\ , ; \n`.

- [ ] **Step 1: Testy** — `feed_contains_google_and_extra_events`, `notes_are_appended_to_description`, `all_day_uses_value_date`, `long_lines_are_folded` (żadna linia > 75 oktetów, sklejony tekst równy oryginałowi), `roundtrip_through_parse_feed` (wynik `render_feed` parsowany przez `ics_import::parse_feed` daje te same tytuły i czasy). FAIL.
- [ ] **Step 2: Implementuj** (crate `icalendar` do budowania albo ręczny writer — wybór wykonawcy, testy decydują). PASS.
- [ ] **Step 3: Commit** `feat: merged ical feed export`.

---

### Task 7: Serwer HTTP i szablony

**Files:**
- Create: `src/web.rs`, `templates/base.html`, `templates/index.html`, `templates/_list.html`, `templates/_month.html`, `static/style.css`
- Test: `tests/web.rs`

**Interfaces:**
- Consumes: `SharedDb`, `Config`, `sync::Metrics`, `agenda::*`, `ics_export::render_feed`.
- Produces:
  ```rust
  pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;
  #[derive(Clone)] pub struct AppState { pub db: SharedDb, pub cfg: Arc<Config>, pub metrics: Arc<sync::Metrics>, pub clock: Clock }
  pub fn router(state: AppState) -> axum::Router;
  ```
  Trasy i zachowanie dokładnie jak spec 5.4 i Global Constraints. `/?view=X` z poprawną wartością → 303 na `/` + `Set-Cookie`; z niepoprawną → ignoruj (render). `?month=YYYY-MM` niepoprawne → bieżący miesiąc. Statyczny CSS wbudowany w binarkę (`include_str!`), serwowany pod `/static/style.<hash>.css` (hash = 8 znaków hex z prostego hasha treści liczonego przy starcie); szablon dostaje ścieżkę. `/metrics` w formacie tekstowym Prometheus:
  `terminy_sync_last_success_timestamp` (gauge, sekundy Unix, 0 gdy nigdy), `terminy_sync_errors_total` (counter), `terminy_events{source="google"|"extra"}` (gauge), `terminy_build_info{version="…"} 1`.
  Stopka: „Ostatnia aktualizacja: <dd.mm.rrrr HH:MM>”; gdy `now − last_success_at > 1 h` lub brak sukcesu — widoczne ostrzeżenie „Dane mogą być nieaktualne”.
  Kanał `/calendar.ics`: `Content-Type: text/calendar; charset=utf-8`. Przycisk „Dodaj do kalendarza”: `webcal://<host z PUBLIC_URL>/calendar.ics` + `<details>` z instrukcją Android (Google Calendar → „Dodaj z adresu URL” z `https://…`) i iOS (stuknij link).

- [ ] **Step 1: Testy** (`AppState` z bazą w pamięci, zegarem stałym `2027-01-10T12:00:00Z`, `oneshot`):
  - `index_renders_both_views_without_cookie` — 200, body zawiera `class="view-list"` i `class="view-month"`, `Cache-Control: max-age=60`, nagłówek CSP z Global Constraints.
  - `view_param_sets_cookie_and_redirects` — `/?view=month` → 303, `Location: /`, `Set-Cookie` zawiera `view=month` i `Max-Age=31536000`.
  - `cookie_selects_single_view` — z `Cookie: view=list` body nie zawiera `class="view-month"`.
  - `escapes_html_in_titles_and_notes` — termin z tytułem `<script>alert(1)</script>` → body zawiera `&lt;script&gt;`, nie zawiera `<script>alert`.
  - `shows_announcement_and_links` / `hides_orphan_notes`.
  - `stale_sync_shows_warning` — `last_success_at` 2 h temu → body zawiera `Dane mogą być nieaktualne`.
  - `post_is_rejected` — `POST /` → 405.
  - `calendar_ics_has_content_type`, `healthz_ok_without_google` (brak sync → 200), `metrics_exposes_sync_gauges` (zawiera trzy nazwy metryk).
  - `static_css_is_immutable` — ścieżka wyciągnięta z HTML zwraca 200 z `immutable`.
  - `page_weight_under_50kb` — 100 terminów w bazie, `len(html) + len(css) < 50_000`.
  FAIL.
- [ ] **Step 2: Implementuj router, handlery i szablony** zgodnie z makietami ze specu 5.5 (lista: kolumna daty + treść, `<details>` „Minione (N)”; siatka: 7 kolumn, `<details>` w komórce; przełącznik linkami `?view=`; tryb ciemny przez `prefers-color-scheme`; bez JS). Nagłówki przez `tower_http::set_header`, 405 przez `MethodRouter` z samymi `get`.
- [ ] **Step 3: Testy** PASS, clippy czysto.
- [ ] **Step 4: Ręczna weryfikacja wyglądu** — `cargo run -- serve` w WSL z `ICS_URL` prawdziwego kanału i `DATABASE_PATH=/tmp/t.db`, otwórz `http://localhost:8080` w przeglądarce wbudowanej, zrzut w trybie mobile (375×812) i desktop. Pokaż Łukaszowi zrzuty.
- [ ] **Step 5: Commit** `feat: public web views, ical feed, health and metrics`.

---

### Task 8: CLI `admin`, `serve`, `healthcheck`

**Files:**
- Create: `src/admin.rs`
- Modify: `src/main.rs`
- Test: `tests/admin.rs` (binarka przez `assert_cmd` z `DATABASE_PATH` w TempDir)

**Interfaces:**
- Consumes: `Db`, `Syncer`, `agenda::{merge, orphan_notes}`, `web::router`.
- Produces (clap, dokładnie te nazwy):
  ```
  terminy admin list [--all] [--json]
  terminy admin google [--from YYYY-MM-DD] [--json]
  terminy admin note add <UID> <TEXT> | note edit <ID> <TEXT> | note rm <ID>
  terminy admin event add --title T --date YYYY-MM-DD [--time HH:MM] [--end-date YYYY-MM-DD] [--end-time HH:MM] [--place P] [--desc D]
  terminy admin event edit <ID> [te same flagi, wszystkie opcjonalne] | event rm <ID>
  terminy admin announce add <TEXT> [--level info|warning] [--from YYYY-MM-DD] [--until YYYY-MM-DD] | announce edit <ID> [...] | announce rm <ID>
  terminy admin link add <LABEL> <URL> [--position N] | link edit <ID> [--label] [--url] [--position] | link rm <ID>
  terminy admin sync
  terminy admin backup <PATH>
  terminy serve
  terminy healthcheck          # GET http://127.0.0.1:$PORT/healthz, exit 0/1, timeout 3 s
  ```
  Daty i godziny w `--date/--time` to czas Warsaw. Bez `--time` → całodniowy. `--until` = koniec wskazanego dnia (północ następnego dnia Warsaw). `list` bez `--all` pokazuje terminy od dziś; zawsze pokazuje osierocone dopiski z oznaczeniem `[osierocony]`. `--json` wypisuje obiekt `{"entries":[…],"notes":[…],"orphans":[…],"announcements":[…],"links":[…]}`. `note add` z `UID`, którego nie ma w `google_events`, kończy się błędem (kod 2) z podpowiedzią `terminy admin google`. Błędy walidacji → stderr po polsku, kod 2; `NotFound` → kod 3. `link add` waliduje URL (`http`/`https`). `serve`: wymaga `ICS_URL`, otwiera bazę, startuje `Syncer::run` i axum na `0.0.0.0:$PORT`, graceful shutdown na SIGTERM. Logi: `tracing-subscriber` JSON na stdout.

- [ ] **Step 1: Testy**:
  - `event_add_then_list_json` — dodanie z `--time 10:00` w dniu 2027-01-14 → JSON ma `starts_at == "2027-01-14T09:00:00Z"`.
  - `event_add_without_time_is_all_day`.
  - `note_add_rejects_unknown_uid` — kod 2, stderr zawiera `terminy admin google`.
  - `rm_missing_returns_code_3`.
  - `announce_until_is_end_of_day`.
  - `link_add_rejects_non_http_url`.
  - `backup_writes_copy`.
  - `orphan_note_is_listed` — dopisek na uid, potem baza dostaje zestaw Google bez tego uid (przez `Db` bezpośrednio) → `list` zawiera `[osierocony]`.
  - `serve_without_ics_url_fails`.
  FAIL.
- [ ] **Step 2: Implementuj**. PASS.
- [ ] **Step 3: Test end-to-end w WSL** — `serve` z prawdziwym `ICS_URL`, `healthcheck` → 0; `admin google` wypisuje terminy z kanału; `admin note add <uid z listy> "Zakres: test"` → widać na stronie bez restartu.
- [ ] **Step 4: Commit** `feat: admin cli, serve and healthcheck commands`.

---

### Task 9: Obraz, wydania, ochrona repo i dokumentacja

**Files:**
- Create: `Dockerfile`, `.dockerignore`, `.github/workflows/release.yml`, `CLAUDE.md`
- Modify: `README.md`, `.github/workflows/ci.yml` (włączenie builda obrazu)

**Interfaces:**
- Consumes: binarka z Task 8; kontrakt deployu z planu vps-iac (`ssh -p $DEPLOY_PORT deploy-terminy@$DEPLOY_HOST prod < app.env`, `IMAGE_TAG` = 40-znakowy SHA). Konto `deploy-terminy` (osobne konto per aplikacja, sudo przypięte do `deploy-app terminy`) zamiast `deploy` ze specu: jedno konto ma jeden klucz w vps-iac.
- Produces: obraz `ghcr.io/lmichno/terminy:<sha>` i `:vX.Y.Z`; środowisko GitHub `production` z: sekretami `DEPLOY_SSH_KEY`, `DEPLOY_HOST`, `DEPLOY_PORT`, `DEPLOY_KNOWN_HOSTS` i zmiennymi `ICS_URL`, `PUBLIC_URL`, `SITE_TITLE`.

- [ ] **Step 1: `Dockerfile`** — etap build na `rust:<wersja>-alpine` (+ `musl-dev`), `cargo build --release --locked`; etap końcowy `gcr.io/distroless/static:nonroot` przypięty digestem; `COPY --from=build … /usr/local/bin/terminy`; pusty katalog `/data` z `--chown=65532:65532`; `ENV DATABASE_PATH=/data/terminy.db`; `EXPOSE 8080`; `ENTRYPOINT ["terminy"]`, `CMD ["serve"]`. Bez `HEALTHCHECK` w obrazie (definiuje go compose w vps-iac: `["CMD","terminy","healthcheck"]`).
- [ ] **Step 2: Weryfikacja** — w `ci.yml` usuń warunek `hashFiles` z kroku build obrazu. Lokalnie brak Dockera: weryfikacja przez zielony CI na PR (Step 8).
- [ ] **Step 3: `release.yml`** — trigger `push: tags: ['v*']`; job `test` (to samo co `ci`); job `image` (`permissions: packages: write`): login GHCR przez `GITHUB_TOKEN`, build+push tagów `${{ github.sha }}` i `${{ github.ref_name }}`; job `deploy` (`environment: production`, `needs: image`): zapis `DEPLOY_SSH_KEY` do pliku `0600`, `DEPLOY_KNOWN_HOSTS` do `known_hosts`, wygenerowanie `app.env` z liniami `IMAGE_TAG=${{ github.sha }}`, `ICS_URL=${{ vars.ICS_URL }}`, `PUBLIC_URL=${{ vars.PUBLIC_URL }}`, `SITE_TITLE=${{ vars.SITE_TITLE }}`, potem `ssh -i key -o UserKnownHostsFile=known_hosts -p "$DEPLOY_PORT" "deploy-terminy@$DEPLOY_HOST" prod < app.env`; job `release` (`permissions: contents: write`): `gh release create "$GITHUB_REF_NAME" --generate-notes`. Sekrety tylko przez `env:` kroku, nigdy w `run:` inline.
- [ ] **Step 4: `README.md`** (po polsku) — co to jest, link do strony, jak subskrybować kanał, jak wydać wersję (`git tag vX.Y.Z && git push origin vX.Y.Z`), rozwój lokalny. **`CLAUDE.md`** — tryb pracy (gałąź → PR → merge przez Łukasza → tag po zgodzie), edycja danych na produkcji: `ssh vps 'sudo terminy <komenda>'` (wrapper z vps-iac), najpierw `sudo terminy list --json`, przed hurtowymi zmianami `sudo terminy backup /data/manual-<data>.db`; to wyjątek od zasady „tylko CI” — dotyczy wyłącznie danych.
- [ ] **Step 5: Commit** `feat: container image, release workflow and docs`.
- [ ] **Step 6: [ZGODA ŁUKASZA] Push** — zapytaj, czy wypchnąć `main` (commit ze specem) i `feat/initial-app`, potem otwórz PR do `main`.
- [ ] **Step 7: [ZGODA ŁUKASZA] Ochrona repo** — przygotuj i pokaż komendy, wykonaj dopiero po zgodzie:
  - ruleset `main`: `POST repos/lmichno/examination_calendar/rulesets` — `target: branch`, `include: ["~DEFAULT_BRANCH"]`, reguły `deletion`, `non_fast_forward`, `pull_request` (0 wymaganych approvali), `required_status_checks` z kontekstem `ci`; `bypass_actors: [{actor_type: RepositoryRole, actor_id: 5, bypass_mode: always}]` (admin).
  - ruleset tagów: `target: tag`, `include: ["refs/tags/v*"]`, reguły `creation`, `update`, `deletion`, ten sam bypass admina.
  - `PUT repos/…/actions/permissions/workflow` `default_workflow_permissions=read`, `can_approve_pull_request_reviews=false`.
  - `PUT repos/…/actions/permissions/fork-pr-contributor-approval` `approval_policy=all_external_contributors`.
  - `PUT repos/…/environments/production` z `deployment_branch_policy: {protected_branches: false, custom_branch_policies: true}` + `POST …/deployment-branch-policies` `{name: "v*", type: "tag"}`.
  - Włącz private vulnerability reporting i Dependabot alerts.
  Weryfikacja: `gh api repos/lmichno/examination_calendar/rulesets` pokazuje 2 rulesety; push testowej gałęzi z force na `main` z innego konta niemożliwy (nie testujemy, sprawdzamy konfigurację).
- [ ] **Step 8: CI na PR zielone** — `gh pr checks` pokazuje `ci` = pass (w tym build obrazu). Merge robi Łukasz.
- [ ] **Step 9: Po stronie Łukasza (lista do przekazania):** sekrety i zmienne środowiska `production` (wartości z vps-iac, klucz deploy terminów), pierwszy tag `v0.1.0` dopiero po wdrożeniu planu vps-iac PR 1, ustawienie pakietu `terminy` w GHCR jako publicznego po pierwszym pushu obrazu.
