# Подключение игры на Go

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
