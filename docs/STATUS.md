# NEUN Mail — статус

Обновлено: 2026-12-25 около 20:15 +05:00. Это handoff после того, как исходный агент остановился по лимиту вывода.

## Кратко

Репозиторий `E:\neun\neun_mail` существует, но приложение пока не запускается: **бэкенд Tauri/Rust в основном написан, Leptos UI ещё нет**. Исходный агент не оставил `README.md`, `AGENTS.md`, `STATUS.md` и не записал заметки в control-plane БД; контекст восстановлен по реальному состоянию файлов и сохранён в БД 25.12.2026.

Control plane: `project:mail_client`, статус `active`; 4 технологии, 1 workspace. Исходники лежат в рабочем дереве git, но до нашего checkpoint-коммита в репозитории не было ни одного коммита.

## Что сохранено

- Бэкенд: 12 `.rs` файлов в `src-tauri/src` (commands, db, error, imap, lib, main, mime, models, secrets, smtp, sync), около 4,3 тыс. строк.
- В `src-tauri/src/lib.rs` зарегистрировано 20 Tauri-команд: аккаунты, папки, письма, синхронизация, флаги, перемещение/удаление, вложения, ссылки, черновики, отправка.
- Клиентский мост: `src/api.rs` — типизированные вызовы этих команд для WASM-фронтенда.
- Конфигурация: `Cargo.toml`, `Cargo.lock`, `Trunk.toml`, `src-tauri/tauri.conf.json`, capabilities, иконки.
- В БД сохранены четыре note: `note:mail_client_brief`, `note:mail_client_references`, `note:mail_client_environment`, `note:mail_client_handoff_20261225`.

## Проверено после остановки агента

- `cargo test --manifest-path E:\neun\neun_mail\src-tauri\Cargo.toml --quiet` — **29 passed, 0 failed** (25.12.2026 ~20:13 +05). Есть предупреждения компилятора: deprecated rustls builder, неиспользуемые методы/поля; это не ошибки сборки.
- `trunk build` — **падает до компиляции**: в `Trunk.toml` строка `tailwindcss = false` не принимается Trunk 0.21.14 (ожидается строка). Кроме того, отсутствуют `src/lib.rs`, `src/main.rs` и `styles.css`, на которые ссылаются `Cargo.toml` и `index.html`.
- Не выполнялись и не подтверждены: Windows desktop-сборка, Android init/build, установка на realme, живая проверка IMAP/SMTP, проверка безопасности на реальном письме/вложении.

`test-output.txt` и `compile-errors.txt` — устаревшие диагностические снимки, им нельзя доверять как текущему статусу. `reports/check-after-limit.log` и `reports/trunk-check-after-limit.log` — наши проверки, они ignored.

## Что дальше

1. Прочитать бриф и ограничения в `note:mail_client_brief`; эталоны — `note:mail_client_references`, окружение — `note:mail_client_environment`.
2. Исправить `Trunk.toml` (проверить `[tools]`), реализовать `src/lib.rs`, `src/main.rs`, `styles.css` и Leptos-компоненты поверх `src/api.rs`.
3. Проверить `trunk build`, `cargo tauri dev`, затем Windows-сборку.
4. Инициализировать `src-tauri/gen/android`, собрать APK и проверить на подключённом устройстве. Учесть уроки `neun_radio` и `neun_rplay` по TLS/JNI, Gradle, SAF/content:// и keystore.
5. Добавить интеграционные тесты IMAP/SMTP на моках или локальном сервере; живой провайдер проверять только с безопасно переданным тестовым аккаунтом.
6. Дописать `README.md`, решить, где вести журнал делегаций, закоммитить следующий этап, обновить note handoff/статус.

## Границы и правила

- MVP: несколько IMAP/SMTP аккаунтов, синхронизация и папки, чтение и действия с письмами, ответ/пересылка/отправка, вложения, черновики, офлайн-кэш SQLite, русский адаптивный UI, светлая/тёмная темы, безопасное хранение секретов и санитизация HTML.
- Вне MVP: OAuth2/Gmail API, Exchange, PGP/S/MIME, календарь, контакты, уведомления, AI-функции, синхронизация между устройствами.
- Секреты не попадают в БД, note, git, логи и сообщения. Эталонные проекты не изменять.
- Актуальный контекст: из `E:\neun\neun_control` выполнить `python scripts/projects.py show mail_client`; заметки также читаются напрямую из SurrealDB `neun/control`.
