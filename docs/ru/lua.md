# Подключение игры на Lua 5.4

Для отдельного проекта см. [установку SDK из GitHub](packages.md). Ниже показана работа с исходниками.

В [папке SDK](https://github.com/10kkyvl/keldryon/tree/main/sdk/lua) возьмите `keldryon.lua` и весь каталог `keldryon/`. Положите их вместе в каталог поиска модулей Lua. Аннотации LuaLS дают подсказки в редакторе. Сетевые вызовы блокируют поток, поэтому выполняйте их вне отрисовки кадра.

## Проверка комнаты

Настройте LuaRocks для той же версии, которую показывает `lua -v`. Установите LuaSocket и dkjson. Для гостевых комнат дополнительно нужны luaossl и заголовочные файлы OpenSSL. В корне проекта с Python 3.11+ выполните

```sh
luarocks install luasocket
luarocks install dkjson
luarocks install luaossl
cargo build --locked
python3 -B tools/examples.py --guest lua
```

Ожидайте `lua guest=ok`. Если модуль не найден, проверьте пути командой `luarocks path`. В игре откройте соединение через `k.open_guest(port)`, отправьте команду через `guest:send` и прочитайте событие через `guest:next()`. После `guest:close()` откройте новое соединение и войдите в комнату с новым номером игрока.

## Чтение профиля

С [утилитами базы данных](clients.md) выполните `python3 -B tools/examples.py --sdk lua`. До выхода из игры передайте в функцию данные `account` из ответа регистрации или входа.

```lua
local k = require("keldryon")
local player = assert(k.player(port, account.token))
local profile, err = player:profile_get({owner_id = account.id})
if not profile then
    return nil, err.code
end
return profile.data, profile.version
```

Для регистрации и входа используйте `k.public`. Клиенты `k.admin` и `k.server` предназначены для доверенных служб. В данных сохранения `k.null` обозначает JSON null, `k.array()` — пустой массив. Если необязательное поле не нужно, пропустите ключ. При ошибке вернутся `nil, err` с полями `err.status` и `err.code`.

На вызов или подключение даётся шесть секунд. Первого байта события гость ждёт до 65 секунд. По истечении срока соединение закрывается. Перед записью пакета сохраните запрос вместе с его идентификатором. При [смене секрета](auth.md) передайте в `k.rotate_secret` функцию, которая вернёт true только после атомарной записи. При сбое вызовите `k.resume_rotation` с промежуточной записью.
