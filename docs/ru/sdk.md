# TypeScript для комнат и RPC

Для подключения из сети настройте [HTTPS, WSS и доверенные адреса узлов](gateway.md). Примеры с номером порта запускаются локально.

Для отдельного проекта см. [установку SDK из GitHub](packages.md). Ниже показана работа с исходниками.

Запустите Node 26 в корне проекта. [Клиент](../../sdk/index.ts) использует встроенные TypeScript и Fetch. Устанавливать пакеты не нужно. Для сравнения с другими языками посмотрите [сохранение уровня](clients.md).

## Именованные методы

Вызовы `player.profile.get({ owner_id: id })` и `player.call("profile.get", { owner_id: id })` выполняют один запрос с одинаковой проверкой данных. У каждой роли свой набор методов. Клиент читает не более 4 МиБ ответа. При повреждённой кодировке UTF-8 вернётся `invalid_response`. Если соединение оборвалось во время записи, сначала прочитайте состояние.

После сборки с [утилитами базы](clients.md) выполните `python3 -B tools/examples.py --sdk ts`. Для повторного сохранения используйте `--replay ts`, для восстановления при сбое записи секрета — `--rotation ts`.

## Гость без PostgreSQL

Проверьте готовый пример на временном сервере. Для сценария нужен Python 3.11+.

```sh
cargo build --locked
python3 -B tools/guest.py
python3 -B tools/guest.py --expired
```

Для своего процесса подставьте его порт. Создайте комнату, передайте второму гостю полученный код и закройте оба соединения после обмена.

```ts
import { openGuest } from "./sdk/guest.ts";

const port = Number(process.argv[2]);
const host = await openGuest(port);
try {
  host.send({ op: "create" });
  const joined = await host.next();
  if (joined.event !== "joined") throw new Error("Комната не создана");
  const peer = await openGuest(port);
  try {
    peer.send({ op: "join", room: joined.room });
    if ((await peer.next()).event !== "joined") throw new Error("Не удалось войти");
    host.send({ op: "say", room: joined.room, text: "hello" });
    const [echo, received] = await Promise.all([host.next(), peer.next()]);
    if (echo.event !== "message" || received.event !== "message" ||
        received.from !== host.id || echo.text !== received.text) {
      throw new Error("Сообщение не доставлено");
    }
    peer.send({ op: "leave" });
    if ((await peer.next()).event !== "left") throw new Error("Не удалось выйти");
  } finally {
    await peer.close();
  }
} finally {
  await host.close();
}
```

Каждый вызов `openGuest` получает новый билет и ждёт `hello`. Одновременно разрешено одно ожидание `next()`. Не отправляйте данные от имени другого игрока. Если соединение закрылось, получите новый билет и снова войдите в комнату. [Список событий и ошибок](protocol.md).

## Профиль игрока

Подключите [локальную базу](api.md). Запускайте пример с тестовой учётной записью. Не сохраняйте токены в исходном коде.

```ts
import { publicClient, playerClient, RpcError } from "./sdk/index.ts";
import type { Output } from "./sdk/index.ts";

async function readProfile(port: number, name: string, secret: string) {
  const login = await publicClient(port).call("auth.login", { name, secret });
  const player = playerClient(port, login.token);
  const key = { owner_id: login.id };
  try {
    const profile: Output<"profile.get"> = await player.call("profile.get", key);
    return profile;
  } catch (error) {
    if (error instanceof RpcError && error.status === 404 && error.code === "not_found") {
      return null;
    }
    throw error;
  } finally {
    await player.call("auth.logout", {});
  }
}
```

## Как выбрать клиент

| Функция | Для чего |
| --- | --- |
| `publicClient(port)` | Регистрация и вход без токена |
| `playerClient(port, token)` | Данные и действия текущего игрока |
| `adminClient(port, key)` | Администрирование из доверенного процесса |
| `serverClient(port, serverToken)` | Запуск и результат одного выделенного матча |

После нового входа или смены секрета создайте новый клиент. Токен живёт в памяти объекта. У запроса есть 6 секунд. Клиент не пересылает файлы cookie, не следует перенаправлениям и не повторяет запись автоматически.

## Ошибки и типы

Для запроса без параметров передавайте `{}`. Используйте `Input<"match.move">` и `Output<"match.move">` для проверки типов. Необязательные поля можно опустить. Поле со значением `null` должно явно допускать его в схеме. Клиент проверяет и вложенные значения. Если ответ оборвался, выясните состояние на сервере до повторной записи.

## Обновление SDK

```sh
python3 -B sdk/generate.py --check
tsc --project sdk/tsconfig.json
node --test sdk/test.mjs sdk/compat.mjs
```

Проверка [совместимости](compatibility.md) предшествует записи файлов. После преднамеренного изменения схем запустите `python3 sdk/generate.py`. Для интеграции с двумя серверами нужны утилиты PostgreSQL 16.

```sh
cargo build --locked
python3 -B tools/alpha.py sdk
```

## Ход на другом сервере

Используйте таблицу доверенных адресов. Клиент перенаправляет ход только на известный узел и сохраняет исходную версию хода.

```ts
import { routedMove } from "./sdk/routing.ts";

const nodes = new Map([[firstId, firstPort], [secondId, secondPort]]);
const { snapshot, source } = await routedMove(nodes, firstId, token, {
  match_id: matchId, version: lastVersion, take: 1
});
```

Храните секреты на стороне доверенной службы. Восстановление после потери ответа на подтверждение описано в разделе [входа](auth.md).

## Как вернуть место в комнате

С Node 26 после `cargo build --locked` запустите `python3 -B tools/examples.py --resume ts`. Ожидайте `resume=ok`. В [примере](../../sdk/examples/resume.mts) оба клиента используют `openRecoverableGuest(port)` из модуля гостевых комнат. Дождитесь `joined` и отправьте `{ op: "say", room, text, seq: guest.nextSequence }`. Перед следующей отправкой дождитесь собственного сообщения.

При обрыве выполните `guest = await guest.resume()`. Для намеренной паузы сначала вызовите `await guest.close()`. Новый клиент сохранит номер игрока и продолжит с последнего события, полученного через `next()`. Если `guest.gap` равно `true`, запросите у игры полное состояние. В комнате хранится только короткая история. Перед повтором той же команды сопоставьте её номер с `guest.nextSequence`. Для окончательного выхода отправьте `leave` и дождитесь `left`.

При `still_connected` прежнее соединение ещё освобождается. Повтор возможен в пределах резерва. При `rate_limited` подождите 10 секунд. При `invalid_resume`, `queue_full` или `session_expired` начните заново. См. [протокол](protocol.md).

## Как пройти гонку Arena

Запустите [пример Node](../../sdk/examples/arena.mts) из корня репозитория. Нужны Node 26, [зависимости Lua](lua.md) для соперника и [утилиты PostgreSQL 16](clients.md).

```sh
cargo build --locked
python3 -B tools/arena_clients.py ts
```

После `ts + lua worker arena=ok` игроки поменяются дорожками и проверят оба режима времени на API. Сценарий сам создаст и удалит временную базу.

Импортируйте `openArena` из `@keldryon/sdk/arena` или `./sdk/arena.ts`. После [выделения сервера](dispatch.md) получите свой билет через `await player.arena.ticket({ match_id })` и передайте его в `await openArena(match_id, ticket, ports)`. В `Map<string, number>` укажите доверенные имена и локальные порты. Прочитайте первое состояние через `await arena.next()`, отправьте `arena.send(true)` и читайте события до `terminal`. Победитель указан в `winner_id`. После записи результата сверьте его через `player.match.get({ match_id })`.

Для [игры с восстановлением](arena.md) войдите или вернитесь через `await openActiveArena(port, token, match_id)`. Когда `state.ready` равно true, отправьте `arena.send(true, state.accepted[state.seat] + 1)`. Оба способа подключения принимают необязательный последний аргумент `AbortSignal`. Вызов `arena.close()` прерывает чтение с кодом `cancelled`, обрыв связи даёт `transport`, а истечение срока выдачи билета — `ticket_expired` на RPC. На отдельном процессе восстановление недоступно.

## Как попробовать отдельный клиент Unity

Откройте исходники репозитория. Экспериментальный пакет `sdk/unity` содержит публичные RPC и операции игрока для одного локального сервера. Генератор читает `api/*.json`. Пакет распространяется отдельно от пяти основных SDK. Используйте одноразовые учётные записи. Клиент C# принимает порт на `127.0.0.1` и хранит токен доступа в памяти.

### Проверка C# без редактора

В корне репозитория понадобятся Python 3.11+, .NET SDK 10 со встроенной библиотекой Newtonsoft.Json, [утилиты PostgreSQL 16](clients.md) и Godot 4.8. В `GODOT_BIN` укажите путь к исполняемому файлу Godot.

```sh
cargo build --locked
python3 -B tools/unity.py --engine "$GODOT_BIN"
```

Дождитесь `.NET + Godot OK`. Оба клиента увидят версию 6 и победу второго игрока. Сценарий проверит единственную награду в PostgreSQL. В отдельной партии вызов C# отменяется после записи хода на сервере. Проверка сверяет один RPC и рост версии на единицу. После завершения временная база удаляется. Для автономной проверки типов и имитации задержанного ответа выполните `python3 -B tools/unity.py --types`. Обе команды работают без редактора Unity.

### Матч в Unity

1. Целевая версия для настольного компьютера — Unity 2022.3 LTS. В окне управления пакетами выберите `Add package from disk` и откройте `sdk/unity/package.json`. Нужна зависимость `com.unity.nuget.newtonsoft-json` версии 3.2.1. Импортируйте пример `Sparks` из пакета. Добавьте `SparksScene` к активному объекту в пустой сцене. Освободите порт 8031.
2. После сборки сервера запустите `python3 -B tools/unity.py --scene --engine "$GODOT_BIN"`. Когда появится `Godot queued`, включите режим игры в течение 60 секунд. В Unity должна появиться строка `Sparks v6 won`, в терминале — подтверждение проверки базы. Для отдельной сборки сохраните сцену, включите её в сборку и запустите приложение на той же машине по сигналу из терминала. Для каждой попытки заново запускайте сценарий.
3. Чтобы проверить отмену, повторите запуск и выгрузите сцену во время RPC. Поздний ответ не должен вызвать обновление объекта или исключение. При досрочном выходе игра прервётся и соперник дождётся тайм-аута. Сцена запоминает `destroyCancellationToken` до первого ожидания и проверяет отмену перед изменением объекта. Сервер может успеть записать ход. При возвращении сначала прочитайте `match.get` с сохранённым идентификатором матча и только потом решайте, нужен ли новый ход.

При обновлении возьмите сервер и пакет из одной версии исходников и заново импортируйте пример. После изменения схем запустите `python3 -B sdk/generate_unity.py`, затем `python3 -B sdk/generate_unity.py --check` и повторите обе проверки. Для изменения типов правьте генератор. Файл `Runtime/Operations.cs` создаётся автоматически.
