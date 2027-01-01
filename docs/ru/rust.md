# Подключение игры на Rust

Для подключения из сети настройте [HTTPS, WSS и доверенные адреса узлов](gateway.md). Примеры с номером порта запускаются локально.

Для отдельного проекта см. [установку SDK из GitHub](packages.md). Ниже показана работа с исходниками.

[Библиотека SDK](https://github.com/10kkyvl/keldryon/tree/main/sdk/rust) использует редакцию Rust 2024. Вызовы блокируют поток, поэтому вынесите их из игрового цикла. Если папка игры лежит рядом с `keldryon`, в каталоге игры с Cargo.toml выполните

```sh
cargo add --path ../keldryon/sdk/rust
```

## Загрузка профиля

В корне Keldryon выполните `cargo build --locked` и `python3 -B tools/examples.py --sdk rust` с [утилитами базы данных](clients.md). При успехе появится `rust level=1`. После `PublicClient::new(port)?.auth_login(...)` передайте данные игрока в функцию чтения.

```rust
use keldryon_sdk::*;

fn load(port: u16, account: &AuthLoginOutput) -> Result<ProfileGetOutput, Error> {
    let player = PlayerClient::new(port, &account.token)?;
    player.profile_get(&ProfileGetInput { owner_id: account.id })
}
```

С помощью `Some(false)` можно явно передать false в необязательном поле. Для данных сохранения есть `json!`. Клиенты `AdminClient` и `ServerClient` оставьте доверенным службам. При сбое проверьте `error.status`, `error.code` и `error.outcome_unknown()`. Если нужно повторить пакетное сохранение, используйте прежний запрос с тем же идентификатором из 32 строчных шестнадцатеричных символов.

## Вход в гостевую комнату

Запустите `python3 -B tools/examples.py --guest rust` без PostgreSQL. Ожидайте `rust guest=ok`. Откройте соединение через `Guest::connect(port)?`, отправьте `GuestCommand::Create` и прочитайте `GuestEvent` через `recv()`. На подключение даётся шесть секунд, на событие — 65 секунд. Если ограничить ожидание через `recv_timeout`, по истечении срока сокет закроется. Подключитесь снова и войдите в комнату с новым номером.

При [смене секрета](auth.md) атомарно сохраняйте каждый результат `Credentials`. Если осталась промежуточная запись `Credentials::Pending`, передайте её в `resume_rotation`. В [примере](https://github.com/10kkyvl/keldryon/blob/main/sdk/rust/examples/rotation.rs) последняя запись прерывается для проверки восстановления.

## Вернуться в гостевую комнату после обрыва

После сборки сервера запустите из корня проекта `python3 -B tools/examples.py --resume rust`. Ожидайте `rust resume=ok`. [Пример с двумя клиентами](https://github.com/10kkyvl/keldryon/blob/main/sdk/rust/examples/resume.rs) работает без PostgreSQL.

1. Подключите обоих гостей через `ResumableGuest::connect(port)?`. Отправьте `ResumableCommand::Create` или `Join` и прочитайте `ResumableEvent::Joined` через `recv()?`. В поле `seq` команды `ResumableCommand::Say` сначала передайте полученное значение `next` (1). Увеличивайте номер после получения своего сообщения от сервера. Повтор номера вернёт `ResumableRejection::InvalidSequence`.
2. После обрыва вызовите `resume()?` на том же объекте в течение 15 секунд. Клиент сам хранит одноразовый ключ и обращается к прежнему процессу. При `still_connected` дождитесь закрытия старого сокета и повторите попытку. При `invalid_resume` откройте нового гостя и войдите заново, если комната ещё существует.
3. Для отправки используйте `info.next`. Если `info.gap` равен false, прочитайте пропущенные сообщения через `recv()?` до `info.cursor` включительно. При true сначала запросите у игры полный снимок. Комната v2 хранит до восьми событий в пределах 12 КиБ.
4. Чтобы освободить место, отправьте `Leave` и получите `Left` перед `close()?`. Если закрыть только сокет, место ненадолго сохранится. Срок исходной сессии остаётся прежним. После перезапуска сервера место теряется.

## Как пройти гонку Arena

Для [примера Rust](https://github.com/10kkyvl/keldryon/blob/main/sdk/rust/examples/arena.rs) нужны Node 26 для соперника и [утилиты PostgreSQL 16](clients.md). Из корня репозитория после `cargo build --locked` запустите `python3 -B tools/arena_clients.py rust`. После строки `rust + ts worker arena=ok` сценарий поменяет игроков местами, проверит оба режима времени на API и удалит временную базу.

После [выделения сервера](dispatch.md) передайте ответ `player.arena_ticket` и доверенную таблицу локальных портов `HashMap<String, u16>` в `Arena::connect(match_id, &ticket, &ports)?`. Прочитайте `arena.recv()?`, отправьте `arena.send(true)?` и читайте до `terminal`. Победитель указан в `winner_id`. После записи результата сверьте его через `player.match_get`.

Для [игры с восстановлением](arena.md) вызовите `Arena::active(port, token, match_id)?`. После готовности передайте следующий номер команды своего места в `arena.send_at(true, seq)?`. Для выхода освободите объект или выполните `arena.close()` между чтениями. Последующее чтение даст `cancelled`, обрыв связи — `transport`, истечение срока выдачи билета — `ticket_expired` на RPC.
