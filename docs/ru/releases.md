# Автономное обновление сервера

[Утилита выпуска](../../tools/releases.py) выбирает исполняемый файл на машине студии. Обновление данных и перезапуск процессов выполняются отдельно. Работайте с доверенными файлами на локальном диске от непривилегированного пользователя. Нужны Python 3.11+, доступный для запуска рабочий каталог и `/usr/bin/openssl`.

## Репетиция на временных файлах

```sh
cargo build --locked
python3 tools/releases.py --test
```

Сценарий проверяет выбор версии, отказ от неподходящего пакета и возврат к предыдущей сборке. Для проверки с базой используйте [репетицию обновления](upgrade.md).

## Подготовка пакета

На доверенной машине сборки задайте `artifact` как путь к одобренному исполняемому файлу. Версии в примере условные. Указывайте фактическую версию собираемого пакета.

```sh
umask 077
version=1.0.0
bundle="$HOME/keldryon-$version"
mkdir "$bundle" &&
cp "$artifact" "$bundle/keldryon" &&
python3 - "$version" "$bundle" <<'PY'
import hashlib, pathlib, sys
folder = pathlib.Path(sys.argv[2])
digest = hashlib.sha256((folder / "keldryon").read_bytes()).hexdigest()
(folder / "manifest").write_bytes(f"keldryon {sys.argv[1]} {digest}\n".encode("ascii"))
PY
```

Задайте `signing_key` как путь к закрытому ключу выпуска на машине подписи. Никогда не переносите его на игровой сервер. Не перезаписывайте существующие файлы.

```sh
/usr/bin/openssl dgst -sha256 -sign "$signing_key" -out "$bundle/manifest.sig" "$bundle/manifest"
/usr/bin/openssl rsa -in "$signing_key" -pubout -out "$HOME/release-public.pem"
```

Передайте на узел пакет и отдельно проверенный открытый ключ. Подпись означает разрешение на исполнение программы, поэтому доверие к источнику обязательно.

## Выбор версии

Инициализируйте только новый узел. Каталог должен принадлежать текущему пользователю.

```sh
node="$HOME/keldryon-node"
python3 tools/releases.py init "$node" "$HOME/release-public.pem"
python3 tools/releases.py install "$node" "$HOME/keldryon-1.0.0" 1.0.0
python3 tools/releases.py status "$node"
"$node/current/keldryon" demo
```

После проверки статуса запускайте выбранный файл.

```sh
"$node/current/keldryon"
```

Для следующего выпуска подготовьте второй одобренный пакет. Сначала сохраните [резервную копию](operations.md) и остановите запись.

```sh
python3 tools/releases.py install "$node" "$HOME/keldryon-1.1.0" 1.1.0
python3 tools/releases.py status "$node"
```

## Возврат

Выберите известную предыдущую версию.

```sh
python3 tools/releases.py rollback "$node" 1.0.0
python3 tools/releases.py status "$node"
```

Сверьте статус и восстановите совместимую базу. Не редактируйте вручную указатели и каталог версий после ошибки. Сохраните диагностические данные без ключей и проверьте активную версию до следующего запуска.
