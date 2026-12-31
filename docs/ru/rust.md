# Подключение игры на Rust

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
