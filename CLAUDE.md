# CLAUDE.md: terminy

Publiczny, read-only terminarz egzaminów (terminy.pamelo.pl). Jedna binarka Rust. Opis, zmienne env i CLI: `README.md`.
Spec: `docs/superpowers/specs/2026-12-15-terminy-design.md`.

## Tryb pracy

- Gałąź → PR → merge robi Łukasz → tag `vX.Y.Z` tylko po jego zgodzie (tag uruchamia wdrożenie na produkcję).
- Push, PR i zmiany ustawień repo na GitHubie tylko po zgodzie.
- Commity i gałęzie po angielsku, bez `Co-Authored-By` i bez „Generated with”. Dokumentacja po polsku.
- Cargo lokalnie tylko w WSL:

```bash
MSYS_NO_PATHCONV=1 wsl -d Ubuntu-26.04 bash -lc 'cd /mnt/c/<ścieżka>/examination_calendar && CARGO_TARGET_DIR=$HOME/target/terminy cargo test --locked'
```

- Brak Dockera lokalnie: build obrazu weryfikuje CI na PR.
- Przed commitem: `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`.

## Dane na produkcji

To wyjątek od zasady „zmiany na serwerze tylko przez CI”, dotyczy wyłącznie danych (SQLite), nie konfiguracji.
Komendy idą przez wrapper z vps-iac (`docker exec -i terminy-prod-app-1 terminy admin "$@"`):

```bash
ssh vps 'sudo terminy list --json'                       # zawsze najpierw: zobacz stan
ssh vps 'sudo terminy google --from 2027-01-01 --json'   # UID zdarzeń Google
ssh vps 'sudo terminy note add <uid> "<tekst>"'
ssh vps 'sudo terminy backup /data/manual-<YYYY-MM-DD>.db'  # przed hurtowymi zmianami
```

- Dopiski przypina się do UID zdarzenia Google, własne terminy to `event add`.
- Nie czytaj `app.env` ani środowiska kontenera (`ICS_URL` siedzi w zmiennych środowiska GitHub `production`, żeby kanał dało się zmienić bez commita; sam kanał jest publiczny).

## Obraz i wdrożenie

- Obraz `ghcr.io/lmichno/terminy`, tagi: pełny SHA (to wdraża skrypt w vps-iac) i `vX.Y.Z`. Nazwa obrazu jest wpisana
  literalnie, bo repo nazywa się inaczej (`examination_calendar`).
- Wersje obrazów bazowych w `Dockerfile` przypięte digestem; podbijamy świadomie.
- Aplikacja nie ma limitu na graceful shutdown: obowiązuje `stop_grace_period` compose (domyślnie 10 s).
- Akcje w workflow przypięte do SHA z komentarzem wersji.
