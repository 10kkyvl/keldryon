# Docker и резервные копии

Пример рассчитан на локальный Docker Engine с контейнерами Linux и сокетом Unix, Compose v2 с поддержкой `--wait`, Python 3.11+ и curl. Проверьте, что Docker работает на этой машине. Выберите свободное имя проекта. Выполняйте команды в корне репозитория.

## Первый запуск

Создайте каталог за пределами репозитория на диске, доступном Docker. Выполните следующий блок только один раз для новой игры. Закрытый каталог защищает файл, который должны прочитать оба пользователя контейнеров.

```sh
export COMPOSE_PROJECT_NAME=keldryon_alpha
export DB_PASSWORD_FILE="$HOME/.keldryon-alpha/db-password"
export APP_DB=keldryon
export APP_PORT=7350
unset KELDRYON_ADMIN_TOKEN
python3 - <<'PY'
import os
from pathlib import Path
import secrets

password = Path(os.environ["DB_PASSWORD_FILE"])
password.parent.mkdir(mode=0o700)
with password.open("x") as stream:
    stream.write(secrets.token_hex(32))
password.chmod(0o444)
PY
```

Сохраните пароль и имена переменных. В новой оболочке повторите только настройку окружения с текущими значениями. Не создавайте пароль заново.

```sh
docker compose up --build --wait
curl -fsS "http://127.0.0.1:$APP_PORT/healthz"
curl -fsS "http://127.0.0.1:$APP_PORT/readyz"
```

Оба запроса должны вернуть `ok`. Первый проверяет процесс, второй — также соединение с базой. PostgreSQL 16 находится во внутренней сети. Консоль администратора требует отдельного ключа. Для остановки используйте `docker compose down`. Флаг `-v` удалит том с данными.

## Перед обновлением

Остановите запись. Проверьте `APP_DB` и выберите новый путь для каждого архива. Сохраните соответствующий исполняемый файл.

```sh
docker compose stop app
archive="$HOME/.keldryon-alpha/before-upgrade.dump"
python3 tools/backup.py dump "$archive"
```

В архиве остаются данные игры и история миграций. Обращайтесь с ним как с секретом. После восстановления игрокам потребуется войти заново.

## Восстановление в новую базу

Используйте только доверенную копию. Восстановление выполняет SQL. Запустите службу базы подходящей версии через `docker compose up -d --wait db`. Выберите неиспользованное имя и не меняйте исходную базу.

```sh
python3 tools/backup.py restore "$archive" recovered_alpha
docker compose exec -T db psql -X -U keldryon -d recovered_alpha \
  -c 'SELECT version FROM keldryon.schema_migrations ORDER BY version' \
  -c 'SELECT count(*) FROM keldryon.accounts'
```

При ошибке импорта новая база может остаться на диске. Проверьте её и выберите другое имя для повторного запуска. Сверьте миграции и количество аккаунтов с исходным снимком. Перед переключением остановите все процессы записи.

```sh
previous_db="$APP_DB"
export APP_DB=recovered_alpha
docker compose up --build --wait
curl -fsS "http://127.0.0.1:$APP_PORT/readyz"
```

Войдите снова и прочитайте известный профиль. Для последующих команд сохраните новое значение `APP_DB`. Возврат к прежней базе потеряет более поздние записи. Сначала согласуйте их перенос.

## Безопасная репетиция

Команда `python3 tools/backup.py --test` использует временную PostgreSQL. Порядок смены узла описан в [регистрации серверов](cluster.md), проверка восстановления — в [переносе игры](recovery.md).
