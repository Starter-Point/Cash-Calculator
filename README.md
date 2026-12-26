# Калькулятор купюр

PWA для касира (`public/index.html`) + Rust-сервер (`server/`), база — Google Таблиця.
Демо — https://calculator.kostashchuk.com. Локально відкрийте http://127.0.0.1:8080 після запуску. Для входу замініть example.cloudflareaccess.com у public/index.html доменом вашої команди Cloudflare Access.

## Запуск

```sh
cp .env.example .env        # заповнити SPREADSHEET_ID, CF_ACCESS_*, ADMIN_*
# ключ service account → secrets/google-sa.json (власник uid 10001 або права на читання)
docker compose up -d --build
docker compose logs -f server
```

Без ключа або доступу до таблиці сервер однаково віддає PWA, а API відповідає 503.
Він повторює підключення кожні 30 с, тож перезапуск не потрібен.

## Google Таблиця

1. Google Cloud → новий проєкт → **APIs & Services → Library → Google Sheets API → Enable**.
2. **IAM & Admin → Service Accounts → Create** (ролі не потрібні) → **Keys → Add key → JSON**.
3. Файл покласти в `secrets/google-sa.json`.
4. У таблиці **Поділитися** → `client_email` із ключа → **Редактор**.

Сервер сам створює аркуші `users` і `snapshots` із заголовками. Таблицю можна правити руками:
сервер перечитує її раз на 15 с (`CACHE_TTL_SECS`). Видалений знімок лишається рядком із заповненим `deleted_at`.
Не відкривай таблицю «за посиланням»: там пошти касирів і знімки.

## Вхід і користувачі

Вхід — Cloudflare Access (код на пошту): застосунок Access закриває `/api`, сервер перевіряє його JWT
(`CF_ACCESS_TEAM`, `CF_ACCESS_AUD` у `.env`) і шукає пошту в аркуші `users`.

Перший адмін — `ADMIN_EMAIL`, коли аркуш `users` порожній. Далі касирів заводить адмін у застосунку:
меню (тап по сумі) → «Касири». Ролі: `cashier`, `admin`, `disabled`. Касир бачить лише знімки своєї точки (`branch`).
Пошту касира треба також дозволити в політиці Access (або дозволити будь-яку пошту — сервер однаково не пустить чужих).

## Розробка

```sh
cd server
docker run --rm -v "$PWD":/src -v calc-cargo-registry:/usr/local/cargo/registry \
  -v calc-target:/src/target -w /src rust:1.92-bookworm cargo test
```
