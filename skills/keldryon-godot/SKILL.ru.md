---
name: keldryon-godot
description: Настройка Godot 4.8 для Keldryon, генерация методов и проверка двух игроков в одной сцене.
license: Apache-2.0
---

# Игра на Godot

Открой [руководство Godot](https://10kkyvl.github.io/keldryon/ru/docs/godot/), examples/godot/pair.gd и sdk/client.gd. Используй обычную стабильную сборку Godot 4.8 или 4.7.2, Python 3.11+ и утилиты PostgreSQL 16.

1. Проверь `python3 sdk/generate.py --check`. Сигнатуры sdk/operations.gd генерируются из api/*.json. Не меняй их вручную.
2. Выполни `cargo build --locked` и `python3 -B tools/godot.py --require-engine`. При необходимости укажи путь через `--engine`. Оставь окна скрытыми, если пользователь не просил их показать.
3. Проверь итог обоих клиентов и одну награду после перезапуска. Данные игрока передавай через стандартный ввод. Не сохраняй токены в сцене.

Если движка нет, прямо укажи, что сцена не запускалась. Сообщи версию движка, путь к сцене и какие результаты подтверждены.

Для гостевых комнат используй sdk/guest.gd и проверь `python3 -B tools/examples.py --guest godot`. Для восстановления после сбоя записи секрета используй sdk/rotation.gd и `--rotation godot`. Проверяй поле данных или ошибки даже при HTTP 200.
