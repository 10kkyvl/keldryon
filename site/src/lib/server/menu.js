// One route per topic. The order also drives previous/next links.
const sections = [
  [
    'Start here',
    'С чего начать',
    [
      ['', 'Overview', 'Обзор'],
      ['install', 'Installation', 'Установка'],
      ['packages', 'Install an SDK', 'Установка SDK'],
      ['clients', 'Save your first profile', 'Первое сохранение'],
      ['skills', 'Agent setup', 'Настройка ИИ']
    ]
  ],
  [
    'Connect clients',
    'Подключение',
    [
      ['protocol', 'WebSocket rooms', 'Комнаты WebSocket'],
      ['lua', 'Lua', 'Lua'],
      ['sdk', 'TypeScript', 'TypeScript'],
      ['go', 'Go', 'Go'],
      ['rust', 'Rust', 'Rust'],
      ['godot', 'Godot', 'Godot'],
      ['unity', 'Unity', 'Unity'],
      ['compatibility', 'Client compatibility', 'Совместимость']
    ]
  ],
  [
    'Build a game',
    'Игровая логика',
    [
      ['api', 'Persistent API', 'API с базой данных'],
      ['auth', 'Authentication', 'Вход и сессии'],
      ['data', 'Profiles & saves', 'Профили и сохранения'],
      ['game', 'Matchmaking', 'Подбор игроков'],
      ['lobby', 'Private lobbies', 'Закрытые лобби'],
      ['party', 'Parties', 'Отряды'],
      ['team-game', 'Two-on-two matches', 'Матчи два на два'],
      ['custom-rules', 'Custom rules in Rust', 'Свои правила на Rust'],
      ['social', 'Friends & groups', 'Друзья и группы'],
      ['notifications', 'Notifications', 'Уведомления'],
      ['economy', 'Rewards & standings', 'Награды и рейтинг']
    ]
  ],
  [
    'Run servers',
    'Серверы',
    [
      ['gateway', 'HTTPS and WSS', 'HTTPS и WSS'],
      ['arena', 'Real-time race', 'Гонка в реальном времени'],
      ['dispatch', 'Dedicated servers', 'Выделенные серверы'],
      ['cluster', 'Regional workers', 'Серверы в регионах'],
      ['console', 'Developer console', 'Консоль разработчика'],
      ['budget', 'Spending limits', 'Лимит расходов'],
      ['projects', 'Project isolation', 'Изоляция проектов']
    ]
  ],
  [
    'Operate & recover',
    'Обслуживание',
    [
      ['operations', 'Docker & backups', 'Docker и резервные копии'],
      ['failover', 'Failover', 'Смена сервера'],
      ['recovery', 'Restore a game', 'Восстановление игры'],
      ['releases', 'Offline updates', 'Обновления без сети'],
      ['byos', 'Studio-owned hosts', 'Серверы студии'],
      ['upgrade', 'Upgrade & rollback', 'Обновление и откат']
    ]
  ],
  [
    'Under the hood',
    'Устройство и замеры',
    [
      ['architecture', 'Architecture', 'Архитектура'],
      ['benchmarks', 'Relay benchmarks', 'Скорость доставки'],
      ['multiload', 'Two-server latency', 'Задержки между узлами']
    ]
  ]
];

export function menu(ru) {
  return sections.map(([en, rus, items]) => [
    ru ? rus : en,
    Object.fromEntries(items.map(([id, a, b]) => [id, ru ? b : a]))
  ]);
}
