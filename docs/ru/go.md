# Подключение игры на Go

Для подключения из сети настройте [HTTPS, WSS и доверенные адреса узлов](gateway.md). Примеры с номером порта запускаются локально.

Для отдельного проекта см. [установку SDK из GitHub](packages.md). Ниже показана работа с исходниками.

Нужны Go 1.26 и [модуль из репозитория](https://github.com/10kkyvl/keldryon/tree/main/sdk/go). Если каталоги игры и `keldryon` лежат рядом и у игры уже есть `go.mod`, выполните в папке игры две команды. Сохраняйте такую замену в Git только при одинаковом расположении каталогов у всей команды.

```sh
go mod edit -replace=github.com/10kkyvl/keldryon/sdk/go=../keldryon/sdk/go
go get github.com/10kkyvl/keldryon/sdk/go
```

## Чтение профиля

В корне Keldryon выполните `cargo build --locked` и `python3 -B tools/examples.py --sdk go` с [утилитами базы данных](clients.md). При успехе появится `go level=1`. В игре создайте клиент через `NewPublic(port)`, вызовите `AuthLogin` и передайте результат в функцию чтения.

```go
package game

import (
    "context"
    "github.com/10kkyvl/keldryon/sdk/go"
)

func Load(ctx context.Context, port int, account keldryon.AuthLoginOutput) (keldryon.ProfileGetOutput, error) {
    player, err := keldryon.NewPlayer(port, account.Token)
    if err != nil {
        return keldryon.ProfileGetOutput{}, err
    }
    return player.ProfileGet(ctx, keldryon.ProfileGetInput{OwnerID: account.ID})
}
```

Чтобы явно передать false в необязательном поле, используйте `keldryon.Ptr(false)`. Для данных JSON есть `keldryon.JSON`. Статус и код ошибки доступны в `*keldryon.Error`. Оставьте `NewAdmin` и `NewServer` в доверенных процессах. Для повторной отправки вызовите `Submit` на том же результате `PrepareBatch` или `PrepareReservation`. До первой отправки сохраните параметры вместе со значением `NewRequestID()`.

## Проверка гостевой комнаты

Выполните `python3 -B tools/examples.py --guest go` без PostgreSQL. При успехе появится `go guest=ok`. Откройте соединение через `OpenGuest(ctx, port)`. Используйте `Create`, `Join`, `Say`, `Leave` и один цикл чтения `Next(ctx)`. Отмена активного ввода или вывода завершает соединение. Вызовите `Close` и создайте нового гостя. Сервер допускает 60 секунд бездействия.

В `RotateSecret` передайте функцию атомарного сохранения. Если в локальной записи есть непустое поле `Next`, вызовите `ResumeRotation` до следующей смены секрета. Подробнее о [восстановлении доступа](auth.md).

## Вернуться в гостевую комнату после обрыва

После сборки сервера запустите из корня проекта `python3 -B tools/examples.py --resume go`. Для [примера с двумя клиентами](https://github.com/10kkyvl/keldryon/blob/main/sdk/go/examples/resume/main.go) PostgreSQL не нужна. При успехе появится `go resume=ok`.

1. Откройте оба соединения через `OpenResumableGuest(ctx, port)`. Создайте комнату v2 или войдите в неё и прочитайте `joined` через `Next(ctx)`. В `Say(ctx, room, text, seq)` начните с `joined.Next` (1). Увеличивайте номер после получения собственного сообщения от сервера. При повторе номера придёт `invalid_sequence`.
2. После обрыва остановите чтение и отправку. В течение 15 секунд вызовите `Resume(ctx)` на том же объекте. SDK сам хранит одноразовый ключ и обращается к прежнему процессу. При `still_connected` дайте старому соединению закрыться и повторите попытку. При `invalid_resume` откройте нового гостя и войдите заново, если комната ещё существует.
3. Для следующей отправки возьмите `info.Next`. Если `info.Gap` равен false, прочитайте пропущенные сообщения через `Next(ctx)` до `info.Cursor` включительно. При true сначала запросите у игры полный снимок состояния. Комната хранит до восьми событий в пределах 12 КиБ.
4. Для выхода вызовите `Leave(ctx)`, дочитайте события до `left` и вызовите `Close()`. Если закрыть только сокет, место ненадолго сохранится. Срок исходной сессии не продлевается. При перезапуске сервера место теряется.

## Как пройти гонку Arena

Для [примера Go](../../sdk/go/examples/arena/main.go) нужны Node 26 для соперника и [утилиты PostgreSQL 16](clients.md). Из корня репозитория после `cargo build --locked` запустите `python3 -B tools/arena_clients.py go`. После строки `go + ts worker arena=ok` сценарий поменяет игроков местами, проверит оба режима времени на API и удалит временную базу.

После [выделения сервера](dispatch.md) передайте ответ `player.ArenaTicket` и доверенную таблицу локальных портов `map[string]int` в `keldryon.OpenArena(ctx, id, ticket, ports)`. Сразу добавьте `defer arena.Close()`. Прочитайте `arena.Next(ctx)`, отправьте `arena.Send(ctx, true)` и читайте до `Terminal`. Победитель указан в `WinnerID`. После записи результата сверьте его через `player.MatchGet`.

Для [игры с восстановлением](arena.md) откройте `keldryon.OpenActiveArena(ctx, port, token, id)` и дождитесь `*state.Ready`. Передайте очередной номер команды своего места в `arena.SendAt(ctx, true, seq)`. Отмена чтения даёт `cancelled`, обрыв связи — `transport`, истечение срока выдачи билета — `ticket_expired` на RPC.
