import { article, guides, methods, describe } from '../../../../lib/server/content.js';
import { menu } from '../../../../lib/server/menu.js';
import { operationExamples, programs } from '../../../../lib/server/examples.js';
import { guide, operation } from '../../../../lib/paths.js';
import { error, redirect } from '@sveltejs/kit';

export function load({ params }) {
  const ru = params.lang === 'ru';
  if (params.id === 'install-ru') redirect(308, guide('install', true));
  const list = guides(ru);
  const index = list.findIndex((g) => g.id === (params.id || ''));
  if (index < 0) error(404, ru ? 'Руководство не найдено' : 'Guide not found');
  const examples = params.id === 'clients' ? programs() : null;
  const name = {
    api: 'auth.register',
    auth: 'auth.me',
    game: 'match.move',
    lobby: 'lobby.create',
    social: 'chat.send',
    party: 'party.confirm',
    data: 'profile.put',
    economy: 'wallet.history',
    notifications: 'notification.wait',
    dispatch: 'arena.ticket'
  }[params.id];
  const sample = name
    ? {
        name,
        code: operationExamples(methods.find((m) => m.name === name)).code,
        summary: describe(name, ru),
        url: operation(name, ru)
      }
    : null;
  const exercise = {
    gateway: {
      name: 'edge',
      title: ru ? 'Войти и восстановить ход' : 'Sign in and recover a move',
      description: ru
        ? 'Выберите SDK. Скрипт запускает тестовый прокси и передаёт данные для входа через стандартный ввод. Подготовьте образы Docker и инструменты из начала руководства.'
        : 'Choose an SDK. The test starts a local gateway and pipes a test login to the client. Prepare the Docker images and tools listed at the top of this guide.'
    },
    arena: {
      name: 'arena',
      title: ru ? 'Гонка двух клиентов' : 'Race two clients',
      description: ru
        ? 'Выберите SDK. Проверка поднимет временную базу, подключит второго игрока на другом языке и сверит финиш с записью на сервере. Для примера на TypeScript также нужна Lua, для остальных нужен Node 26.'
        : 'Choose an SDK. The runner creates a disposable database, pairs you with a different SDK and checks the finish against the server record. TypeScript needs Lua for its opponent. Other clients need Node 26.'
    },
    clients: {
      name: 'session',
      title: ru ? 'Повторный вход в игру' : 'Sign back into the game',
      description: ru
        ? 'Проверьте, как клиент реагирует на истечение сессии при сохранении и ожидании событий. После подтверждения входа игра заново читает состояние. Запись не повторяется автоматически.'
        : 'Let the session expire during a save and while waiting for events. After the player signs in again, the game reads the current state without repeating the write.'
    },
    protocol: {
      name: 'resume',
      title: ru ? 'Возврат в комнату' : 'Rejoin a room',
      description: ru
        ? 'Оборвите связь, получите два пропущенных сообщения и повторите команду. После следующего обрыва история уже не поместится в буфер. Проверьте, как игра получает полное состояние.'
        : 'Disconnect, recover two messages and retry a command. The next interruption exceeds the history window. Check how the game refreshes its state.'
    },
    auth: {
      name: 'rotation',
      title: ru ? 'Сбой при смене секрета' : 'Interrupted secret rotation',
      description: ru
        ? 'Пример прерывает запись после подтверждения и восстанавливает доступ. Отзывать вторую сессию можно только у созданного здесь тестового игрока.'
        : 'Interrupt the local write after confirmation and recover access. Only the new test account is known to have no other devices.'
    },
    data: {
      name: 'replay',
      title: ru ? 'Повтор сохранения' : 'Repeat a save',
      description: ru
        ? 'Отправьте один набор изменений дважды. Номер версии и квитанция должны совпасть.'
        : 'Send the same batch twice. Verify that both the version and the receipt match.'
    }
  }[params.id];
  return {
    exercise: exercise ? { ...exercise, code: programs(exercise.name) } : null,
    sample,
    doc: article(list[index], ru),
    groups: menu(ru),
    prev: list[index - 1],
    next: list[index + 1],
    examples
  };
}
