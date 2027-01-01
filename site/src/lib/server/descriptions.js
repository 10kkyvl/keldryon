export const descriptions = {
  'admin.incidents': [
    'Follow an operation from the first attempt to the outcome in this project.',
    'Показывает попытку и итог операции в текущей игре.'
  ],
  'season.top': [
    'Read the current monthly standings or the final scores for a past month.',
    'Показывает рейтинг текущего месяца или итоги завершённого сезона.'
  ],
  'tournament.create': [
    'Open registration for a knockout tournament in one region.',
    'Открывает регистрацию на турнир с выбыванием в одном регионе.'
  ],
  'tournament.join': [
    'Enter a tournament before the bracket is set.',
    'Регистрирует игрока до формирования турнирной сетки.'
  ],
  'tournament.start': [
    'Close registration and seed the first round.',
    'Закрывает регистрацию и определяет пары первого раунда.'
  ],
  'tournament.get': [
    'Read the bracket, deadlines and winners.',
    'Показывает сетку, сроки и победителей.'
  ],
  'tournament.play': [
    'Open the match for your bracket slot.',
    'Открывает матч для вашей пары в сетке.'
  ],
  'tournament.result': [
    'Advance the winner using the result saved by the server.',
    'Проводит победителя дальше по сохранённому сервером результату.'
  ],
  'spectator.invite': [
    'Let one player watch a limited view of this match.',
    'Приглашает одного игрока посмотреть открытую часть матча.'
  ],
  'spectator.get': [
    'Read the score and version while your invitation is valid.',
    'Показывает остаток и версию матча, пока приглашение действует.'
  ],
  'spectator.revoke': [
    'End the invited player’s access to this match.',
    'Закрывает зрителю доступ к этому матчу.'
  ],
  'team.join': [
    'Queue your confirmed party for a team match in one region.',
    'Ставит готовый отряд в очередь на командный матч в выбранном регионе.'
  ],
  'team.cancel': [
    'Remove your party from the waiting queue.',
    'Снимает ваш отряд с очереди до подбора соперника.'
  ],
  'team.current': [
    'Find your open team queue or current team match.',
    'Показывает вашу заявку или текущий командный матч.'
  ],
  'team.ready': [
    'Confirm your seat or decline the match before play starts.',
    'Подтверждает место или отменяет матч до начала игры.'
  ],
  'team.get': [
    'Read the saved board, roster, pinned rules and outcome.',
    'Показывает сохранённое поле, составы, версию правил и итог.'
  ],
  'team.move': [
    'Submit a game command for the current board version.',
    'Отправляет игровую команду для текущей версии поля.'
  ],
  'team.history': [
    'Read your completed team games, including losses.',
    'Показывает ваши завершённые командные матчи, включая поражения.'
  ],
  'admin.me': [
    'Check which staff role this key grants.',
    'Проверяет, какая роль доступна по этому ключу.'
  ],
  'admin.staff': [
    'List staff keys by ID without showing the keys themselves.',
    'Показывает номера и роли выданных ключей без самих ключей.'
  ],
  'admin.grant': [
    'Issue a support or operator key. Save it before closing the response.',
    'Выдаёт ключ сотруднику. Сохраните его сразу, повторно получить значение нельзя.'
  ],
  'admin.revoke_staff': ['Revoke one staff key by its ID.', 'Отзывает один ключ сотрудника по номеру.'],
  'admin.reports': [
    'List chat reports awaiting a decision.',
    'Возвращает жалобы на сообщения, которые ещё не рассмотрены.'
  ],
  'admin.resolve': [
    'Dismiss a report or remove the reported message.',
    'Отклоняет жалобу или удаляет сообщение.'
  ],
  'admin.overview': [
    'Count accounts, sessions and matches in this game.',
    'Показывает число аккаунтов, сессий и матчей этой игры.'
  ],
  'admin.players': [
    'Find players by name prefix. Continue with the last page’s cursor.',
    'Ищет игроков по началу имени. Для следующей страницы передайте курсор предыдущей.'
  ],
  'admin.sessions': [
    'Inspect a player’s live sessions without exposing their tokens.',
    'Показывает действующие сессии игрока без токенов.'
  ],
  'admin.access': [
    'Disable a player or let them sign in again. Disabling ends their sessions.',
    'Отключает игрока или снова разрешает вход. При отключении сессии завершаются.'
  ],
  'admin.revoke': [
    'Sign a player out on all devices without disabling the account.',
    'Завершает все сессии игрока, сохраняя возможность войти снова.'
  ],
  'admin.audit': [
    'Review the last 50 account administration events, newest first.',
    'Возвращает последние 50 действий с аккаунтами от новых к старым.'
  ],
  'auth.register': [
    'Create an account. Store the returned secret securely before leaving this screen.',
    'Создаёт аккаунт. Сохраните полученный секрет для следующего входа.'
  ],
  'auth.login': [
    'Open a new session with the player’s name and local secret.',
    'Открывает новую сессию по имени и локальному секрету.'
  ],
  'auth.login_external': [
    'Sign in through an existing link using fresh proof from the provider.',
    'Открывает сессию по действующей привязке и новому подтверждению от провайдера.'
  ],
  'auth.link': [
    'Attach a verified external identity to the signed-in player.',
    'Привязывает подтверждённую внешнюю учётную запись к текущему игроку.'
  ],
  'auth.identities': [
    'List the providers linked to this account.',
    'Показывает привязки текущего аккаунта.'
  ],
  'auth.unlink': [
    'Remove a specific sign-in method using its link ID and the local secret.',
    'Удаляет способ входа по номеру привязки и локальному секрету.'
  ],
  'auth.me': [
    'Read the ID and name of the signed-in player.',
    'Возвращает номер и имя текущего игрока.'
  ],
  'auth.sessions': [
    'Find the current session and other active sessions for this player.',
    'Показывает активные сессии игрока и отмечает текущую.'
  ],
  'auth.revoke': [
    'Close a specific session by session ID. Other devices stay signed in.',
    'Завершает указанную сессию. Остальные устройства остаются подключёнными.'
  ],
  'auth.logout': [
    'End the current session. This token will stop working.',
    'Завершает текущую сессию. Этот токен больше не сработает.'
  ],
  'auth.rotate': [
    'Replace the secret in one step. New clients should use the two-step flow to recover from lost replies.',
    'Меняет секрет за один шаг. Для новых клиентов безопаснее два шага с подтверждением.'
  ],
  'auth.rotate_begin': [
    'Propose a replacement secret. Keep the old one until confirmation succeeds.',
    'Создаёт новый секрет для подтверждения. Сохраните старый до завершения смены.'
  ],
  'auth.rotate_confirm': [
    'Confirm the proposed secret from the original session and replace prior sessions.',
    'Подтверждает предложенный секрет из исходной сессии и заменяет прежние сессии.'
  ],
  'admin.identity_proof': [
    'Issue one short-lived proof after your studio verifies the external player.',
    'Выдаёт одноразовое подтверждение после проверки игрока студией.'
  ],
  'admin.budget': [
    'Read the current period, spending ceiling and occupied slots.',
    'Возвращает текущий период, лимит расходов и число занятых мест.'
  ],
  'admin.limit': [
    'Change the spending ceiling using the latest policy revision.',
    'Меняет лимит расходов по актуальной редакции настроек.'
  ],
  'admin.quote': [
    'Estimate capacity and price in cents without reserving anything.',
    'Рассчитывает вместимость и цену в центах без бронирования.'
  ],
  'admin.reserve': [
    'Reserve the quoted capacity. Reuse the complete request if the response is lost.',
    'Бронирует ресурсы по расчёту. При потере ответа повторите весь запрос без изменений.'
  ],
  'admin.statement': [
    'Read budget history one page at a time in ascending ID order.',
    'Возвращает страницу истории бюджета по возрастанию номера события.'
  ],
  'admin.nodes': [
    'Inspect registered workers, heartbeat deadlines and free capacity.',
    'Показывает узлы, сроки регистрации и свободные места.'
  ],
  'admin.drain': [
    'Stop assigning new games to a worker. Set seconds to zero to resume.',
    'Останавливает назначение новых игр на узел. Для возобновления передайте ноль секунд.'
  ],
  'profile.get': [
    'Load your private profile and the version required for the next write.',
    'Читает ваш закрытый профиль и версию для следующей записи.'
  ],
  'profile.put': [
    'Create a profile with version zero or replace it using the current version.',
    'Создаёт профиль с версией 0 или заменяет данные по актуальной версии.'
  ],
  'profile.delete': [
    'Delete your profile only if its version still matches.',
    'Удаляет профиль только при совпадении версии.'
  ],
  'object.get': [
    'Read one named save you own or can view.',
    'Читает одну доступную запись по имени и номеру владельца.'
  ],
  'object.put': [
    'Create or replace one named save. Choose whether other players can read it.',
    'Создаёт или заменяет именованное сохранение с выбранной видимостью.'
  ],
  'object.delete': [
    'Delete one named save using its current version.',
    'Удаляет одно именованное сохранение по текущей версии.'
  ],
  'object.batch': [
    'Commit up to eight changes together. Give every new batch a unique request ID.',
    'Сохраняет до восьми изменений вместе. Для нового пакета нужен новый номер запроса.'
  ],
  'object.get_many': [
    'Load several parts of one save from a consistent snapshot.',
    'Читает несколько частей сохранения из одного снимка.'
  ],
  'object.list': [
    'List visible saves for one owner, one page at a time.',
    'Постранично показывает доступные сохранения одного игрока.'
  ],
  'admin.rule': [
    'Inspect a rule revision before retiring it or activate it for new games.',
    'Проверяет редакцию правил перед удалением или назначает её для новых матчей.'
  ],
  'match.revision': [
    'Find the exact rule revision pinned when this match started.',
    'Показывает редакцию правил, закреплённую за матчем.'
  ],
  'admin.allocate': [
    'Assign a dedicated match to a trusted server and issue its credentials once.',
    'Назначает матч доверенному серверу и однократно выдаёт данные подключения.'
  ],
  'admin.assign': [
    'Reserve a worker with a fresh server token. Repeat the same call after a lost reply.',
    'Бронирует процесс с новым серверным токеном. Если ответ потерян, повторите тот же вызов.'
  ],
  'admin.assignment': [
    'Inspect an assignment or cancel it before the worker starts.',
    'Показывает состояние назначения или отменяет его до подтверждения запуска.'
  ],
  'server.started': [
    'Confirm the allocated worker is ready for the two players.',
    'Подтверждает готовность выделенного процесса принять двух игроков.'
  ],
  'arena.ticket': [
    'Get your seat ticket and the assigned server name.',
    'Возвращает ваш билет на место и имя назначенного сервера.'
  ],
  'server.result': [
    'Commit the worker’s final result. A replay cannot grant another award.',
    'Записывает итог матча. Повтор того же результата не добавит вторую награду.'
  ],
  'inventory.catalog': [
    'Look up the names of items the game can award.',
    'Возвращает названия предметов, которые выдаёт игра.'
  ],
  'inventory.list': [
    'Read the player’s item counts.',
    'Показывает количество предметов каждого вида у игрока.'
  ],
  'inventory.history': [
    'Trace each item grant to an achievement and match.',
    'Показывает достижение и матч, за которые выдан каждый предмет.'
  ],
  'wallet.get': ['Check the current coin balance.', 'Показывает текущий баланс монет.'],
  'wallet.history': [
    'Read recent awards and continue backwards with the oldest ID on the page.',
    'Показывает начисления. Для следующей страницы передайте номер самой старой записи.'
  ],
  'leaderboard.top': [
    'List the highest scores and global ranks.',
    'Возвращает лучшие результаты и места в общем рейтинге.'
  ],
  'leaderboard.me': [
    'Read your score. Rank is null until your first win.',
    'Возвращает ваши очки. До первой победы место в рейтинге равно null.'
  ],
  'queue.join': [
    'Wait for an opponent with matching settings or start a ready check immediately.',
    'Ставит в очередь или начинает проверку готовности с подходящим соперником.'
  ],
  'queue.cancel': [
    'Cancel only the waiting ticket with this ID.',
    'Отменяет только указанную активную заявку на подбор.'
  ],
  'match.current': [
    'Recover the current queue or match after reconnecting.',
    'Помогает вернуться в очередь или матч после переподключения.'
  ],
  'match.rules': [
    'Check which ruleset the participants agreed to play.',
    'Возвращает выбранный для матча набор правил.'
  ],
  'match.route': [
    'Resolve the current owner before sending a move. Use a trusted address map.',
    'Показывает владельца матча перед ходом. Адрес берите из доверенной таблицы.'
  ],
  'match.get': [
    'Read the last committed match state, including the final outcome.',
    'Показывает последнее сохранённое состояние матча, включая итог.'
  ],
  'match.ready': [
    'Accept or decline this match before the ready check expires.',
    'Подтверждает участие или отклоняет матч до истечения срока готовности.'
  ],
  'match.move': [
    'Take sparks on your turn. Use the version from the latest match snapshot.',
    'Забирает искры в ваш ход. Передайте версию из последнего снимка матча.'
  ],
  'lobby.create': [
    'Open a private lobby with two to eight seats including your own.',
    'Создаёт закрытое лобби на 2–8 игроков, включая владельца.'
  ],
  'lobby.current': [
    'Find the lobby holding your seat after reconnecting.',
    'Находит лобби, в котором за вами сохранилось место.'
  ],
  'lobby.get': [
    'Check who is seated and who is still present.',
    'Показывает участников и отмечает, кто сейчас на связи.'
  ],
  'lobby.invite': [
    'Invite an account to your lobby. Invitations do not reserve seats.',
    'Приглашает игрока в ваше лобби. Приглашение не занимает место.'
  ],
  'lobby.invitations': [
    'List your pending lobby invitations and their deadlines.',
    'Показывает ваши приглашения в лобби и сроки их действия.'
  ],
  'lobby.join': [
    'Use an invitation to claim an open seat.',
    'Занимает свободное место по приглашению.'
  ],
  'lobby.heartbeat': [
    'Refresh your lobby presence. Send every ten seconds while connected.',
    'Обновляет присутствие в лобби. Отправляйте сигнал каждые десять секунд.'
  ],
  'lobby.leave': [
    'Give up your seat and pass ownership on if needed.',
    'Освобождает ваше место и при необходимости передаёт права владельца.'
  ],
  'lobby.start': [
    'Start a ready check for two present players as the lobby owner.',
    'Владелец начинает проверку готовности двух присутствующих игроков.'
  ],
  'party.create': [
    'Form a temporary party and take the first seat.',
    'Создаёт временный отряд. Лидер занимает первое место.'
  ],
  'party.get': [
    'Read the roster, leader and revision before confirming.',
    'Возвращает состав, лидера и редакцию для подтверждения.'
  ],
  'party.invite': ['Invite a friend to this party as its leader.', 'Лидер приглашает друга в отряд.'],
  'party.invitations': [
    'Find outstanding invitations to join a party.',
    'Возвращает активные приглашения в отряды.'
  ],
  'party.accept': [
    'Take an available seat in the inviting party.',
    'Занимает свободное место в отряде по приглашению.'
  ],
  'party.decline': ['Decline a party invitation.', 'Отклоняет приглашение в отряд.'],
  'party.leave': [
    'Leave the party. A leader can nominate the next leader.',
    'Выводит игрока из отряда. Лидер может указать преемника.'
  ],
  'party.confirm': [
    'Set your readiness for this roster revision.',
    'Подтверждает или снимает готовность для текущего состава.'
  ],
  'friend.block': [
    'Block new invitations and friend requests between these players.',
    'Блокирует новые приглашения и заявки в друзья между игроками.'
  ],
  'friend.unblock': [
    'Allow new requests without restoring old invitations.',
    'Разрешает новые запросы. Старые приглашения не восстанавливаются.'
  ],
  'friend.blocks': [
    'Review your mute and block settings by player.',
    'Показывает, чьи сообщения скрыты и кто заблокирован.'
  ],
  'chat.mute': [
    'Hide another player’s messages from your account.',
    'Скрывает сообщения выбранного игрока для вашего аккаунта.'
  ],
  'chat.unmute': ['Show the player’s messages again.', 'Снова показывает сообщения выбранного игрока.'],
  'chat.report': [
    'Report a visible message from another group member.',
    'Отправляет жалобу на видимое сообщение другого участника группы.'
  ],
  'friend.find': [
    'Find an enabled player by exact account name.',
    'Ищет активного игрока по точному имени аккаунта.'
  ],
  'friend.request': [
    'Send a friend request to another player.',
    'Отправляет другому игроку заявку в друзья.'
  ],
  'friend.accept': [
    'Accept an incoming request using the sender’s player ID.',
    'Принимает входящую заявку по номеру отправителя.'
  ],
  'friend.decline': ['Reject an incoming friend request.', 'Отклоняет входящую заявку в друзья.'],
  'friend.remove': [
    'End a friendship or cancel an outgoing request.',
    'Удаляет друга или отменяет исходящую заявку.'
  ],
  'friend.list': [
    'Read friends and pending requests in player ID order.',
    'Возвращает друзей и заявки по возрастанию номера игрока.'
  ],
  'group.create': [
    'Start a chat group and become its owner.',
    'Создаёт группу для общения и назначает создателя владельцем.'
  ],
  'group.invite': ['Invite a friend to a group you own.', 'Приглашает друга в вашу группу.'],
  'group.accept': ['Join the group that invited you.', 'Принимает приглашение в группу.'],
  'group.decline': ['Decline a group invitation.', 'Отклоняет приглашение в группу.'],
  'group.list': [
    'Find your groups and outstanding invitations.',
    'Показывает ваши группы и приглашения.'
  ],
  'group.members': [
    'List members of a group you belong to.',
    'Возвращает список участников вашей группы.'
  ],
  'group.kick': ['Remove a member from a group you own.', 'Исключает участника из вашей группы.'],
  'group.leave': [
    'Leave the group and stop receiving its chat.',
    'Выводит из группы и закрывает доступ к её чату.'
  ],
  'group.disband': [
    'Close a group you own for all members.',
    'Распускает вашу группу для всех участников.'
  ],
  'chat.send': [
    'Post one group message. Retrying creates another message.',
    'Публикует сообщение в группе. Повторная отправка создаст второе сообщение.'
  ],
  'chat.list': [
    'Read retained group messages after a message ID.',
    'Читает доступные сообщения группы после указанного номера.'
  ],
  'notification.list': [
    'Read the latest notifications for the signed-in account.',
    'Возвращает последние уведомления текущего аккаунта.'
  ],
  'notification.ack': [
    'Mark a notification as read on all devices.',
    'Помечает уведомление прочитанным на всех устройствах.'
  ],
  'notification.wait': [
    'Wait up to two seconds for new events after the supplied cursor.',
    'Ждёт до двух секунд появления событий после указанного курсора.'
  ]
};
