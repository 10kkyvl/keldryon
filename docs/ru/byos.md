# Управление сервером студии

Студия может принимать локальные запросы на выбор одобренной сборки и затем отозвать доступ. [Утилита](../../tools/byos.py) обрабатывает один запрос за запуск. Она не слушает сетевой порт.

## Сначала проверьте на временном узле

```sh
cargo build --locked
python3 -B tools/byos.py --test
```

Используйте Python 3.11+ с SQLite и отдельную непривилегированную учётную запись. Не давайте ей доступ к рабочей базе, личным файлам, административным правам или сокету Docker. Утилита запускает проверяемую программу с правами этой записи.

## Подключение

Задайте `base` как путь к закрытому локальному каталогу за пределами проекта. Подготовьте [пакеты выпусков](releases.md) и независимо проверьте открытый ключ. Следующую команду выполняют один раз.

```sh
umask 077
workspace="$base/studio"
python3 -B tools/byos.py enroll "$workspace" "$base/release-public.pem"
```

Секрет доступа хранится в `access.token`. Не выводите его на экран. Оператор контролирует каталог и заранее размещает только разрешённые пакеты.

## Выбрать сборку

```sh
cp -R "$base/keldryon-1.0.0" "$workspace/bundles/1.0.0"
cp -R "$base/keldryon-1.1.0" "$workspace/bundles/1.1.0"
chmod 700 "$workspace/bundles/1.0.0" "$workspace/bundles/1.1.0"

studio_release_request() {
    { cat "$workspace/access.token" && printf '%s\n' "$1"; } |
        python3 -B tools/byos.py request "$workspace"
}

studio_release_request '{"op":"status","request_id":"inspect-01"}'
studio_release_request '{"op":"install","version":"1.0.0","request_id":"install-01"}'
```

Утилита получает строку токена, затем один объект JSON и конец ввода. Общий предел — 4096 байт. Ввод с терминала отклоняется. У каждого нового запроса должен быть отдельный `request_id`. Для выбора передаётся версия, а не произвольный путь.

```sh
studio_release_request '{"op":"install","version":"1.1.0","request_id":"install-02"}'
studio_release_request '{"op":"status","request_id":"inspect-02"}'
studio_release_request '{"op":"rollback","version":"1.0.0","request_id":"rollback-01"}'
```

## Если ответ потерялся

Сначала проверьте состояние новым запросом и сопоставьте его с журналом. Повтор занятого номера не выполняет операцию заново. Журнал открывайте только для чтения.

```sh
python3 -B - "$workspace/control.sqlite3" <<'PY'
from pathlib import Path
import sqlite3, sys
db = sqlite3.connect(Path(sys.argv[1]).absolute().as_uri() + "?mode=ro", uri=True)
for row in db.execute("SELECT ts, outcome, op, version, hex(request) FROM audit ORDER BY rowid"):
    print(*row)
db.close()
PY
```

## Отозвать доступ

Следующий шаг прекращает делегированное управление. Выполните его только при завершении доступа. Студия может продолжать локальную работу самостоятельно.

```sh
python3 -B tools/byos.py revoke "$workspace"
python3 -B tools/releases.py status "$workspace/node"
"$workspace/node/current/keldryon" demo
```

Отзыв не завершает уже запущенные игровые процессы и не восстанавливает базу. Сведения о совместимости сборок есть в [порядке обновления](upgrade.md).
