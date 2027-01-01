# Установка SDK из GitHub

Найдите [выпуск Keldryon](https://github.com/10kkyvl/keldryon/releases) для своей версии сервера. Команды ниже рассчитаны на `vX.Y.Z`. Если читаете исходный Markdown, подставьте тег вместо `vX.Y.Z` и возьмите точное имя пакета Lua со страницы выпуска.

**Сначала найдите файл `SHA256SUMS`.** Он появится после проверки установки всех пакетов выпуска. Если тега или файла пока нет, запустите [примеры из исходников](clients.md). Для игры достаточно одного раздела ниже. Сервер запускается отдельно. Работайте локально с тестовыми данными.

## TypeScript

В каталоге проекта на Node 26 установите пакет с модулями ESM и описаниями типов.

```sh
npm install https://github.com/10kkyvl/keldryon/releases/download/vX.Y.Z/keldryon-sdk.tgz
```

```ts
import { publicClient } from "@keldryon/sdk";
import { openGuest } from "@keldryon/sdk/guest";
```

В [примерах TypeScript](sdk.md) используются относительные пути внутри репозитория. В игре импортируйте модули из пакета, как показано выше. Сохраните файл фиксации зависимостей.

## Go

В каталоге проекта на Go 1.26 с файлом `go.mod` выполните

```sh
go get github.com/10kkyvl/keldryon/sdk/go@vX.Y.Z
```

Импортируйте `github.com/10kkyvl/keldryon/sdk/go`, как в [примере Go](go.md). Перед проверкой установленной версии уберите локальную подмену модуля из `go.mod`. В Git модулю соответствует тег `sdk/go/vX.Y.Z`.

## Rust

В каталоге проекта Cargo с поддержкой редакции Rust 2024 выполните

```sh
cargo add keldryon-sdk --git https://github.com/10kkyvl/keldryon.git --tag vX.Y.Z
```

Запустите `cargo check`. В [примере Rust](rust.md) библиотека импортируется как `keldryon_sdk`. Вызовы блокируют поток. Если нужен локальный путь к зависимости, распакуйте `keldryon-rust.zip`. Исходники модуля Go лежат в `keldryon-go.zip`.

## Lua

Настройте LuaRocks для Lua 5.4. Для сборки зависимостей могут понадобиться компилятор C и заголовочные файлы Lua и OpenSSL.

```sh
luarocks --lua-version=5.4 install https://github.com/10kkyvl/keldryon/releases/download/vX.Y.Z/keldryon-X.Y.Z-1.src.rock
```

Выполните `lua -e 'require("keldryon")'` на Lua 5.4. При успехе команда ничего не выведет. Если модуль не найден, проверьте [пути поиска Lua](lua.md). В имени пакета LuaRocks перед суффиксом предварительной версии ставится точка.

## Godot

Скачайте `keldryon-godot.zip` со страницы выпуска и распакуйте рядом с `project.godot`. Для установки через [GodotEnv](https://github.com/chickensoft-games/GodotEnv) добавьте зависимость в файл `addons.json` в корне проекта. Сохраните остальные дополнения.

```json
{
  "addons": {
    "keldryon": {
      "url": "https://github.com/10kkyvl/keldryon.git",
      "checkout": "vX.Y.Z",
      "subfolder": "addons/keldryon"
    }
  }
}
```

```sh
godotenv addons install
```

При обоих способах подключите клиент в скрипте на Godot 4.8 или 4.7.2.

```gdscript
const Client = preload("res://addons/keldryon/operations.gd")
```

`preload()` есть в Godot. Скрипт `operations.gd` входит в SDK и лежит рядом с `client.gd`. Создавать эти файлы вручную не нужно.

Начните со [сцены для двух игроков](godot.md). Включать плагин в редакторе не нужно.

## Unity

Для локальных RPC на C# установите `keldryon-unity.tgz` через Unity Package Manager. В выпуске `v0.4.0` доступна только версия из исходников. [Инструкция для Unity](unity.md) описывает оба способа и запуск матча с Godot.

## Проверка и откат

Сравните SHA-256 каждого загруженного файла со строкой в `SHA256SUMS`. Например, на macOS выполните `shasum -a 256 keldryon-godot.zip`, на Linux — `sha256sum keldryon-godot.zip`. При расхождении остановите установку.

В том же выпуске есть руководства `docs-ru.md` и [навыки для ИИ](skills.md) в `skills-ru.zip`. Для отката верните предыдущий тег, зафиксированные зависимости и дополнение той же версии. Перед переключением проверьте [совместимость сервера](compatibility.md).
