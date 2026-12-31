<script>
  import { ArrowRight, ArrowUpRight } from '@lucide/svelte';
  import { guide, repo } from './paths.js';

  let { frames, ru } = $props();
  let steps = $derived(
    ru
      ? [
          [
            'Создать',
            'Сервер создаёт комнату и добавляет в неё первого игрока. Вместо R сервер вернёт случайный код.'
          ],
          [
            'Войти',
            'Второй игрок вводит код, полученный от первого. Теперь оба могут писать в комнату.'
          ],
          [
            'Отправить',
            'Оба игрока получают сообщение, в том числе сам отправитель. Его номер подставляет сервер.'
          ],
          [
            'Отказ',
            'Третий игрок состоит в другой комнате. Только он видит ошибку. В комнату R сообщение не попадёт.'
          ],
          [
            'Выйти',
            'Второй игрок вышел из комнаты. Соединение осталось открытым. Когда выйдет последний игрок, код перестанет работать.'
          ]
        ]
      : [
          [
            'Create',
            'The server creates a room and puts player 1 in it. R stands for the random code it returns.'
          ],
          [
            'Join',
            'Player 2 joins with the code from player 1. Both players can now send messages to the room.'
          ],
          [
            'Send',
            'Both players get the message, including the sender. The server supplies the sender’s ID.'
          ],
          [
            'Blocked',
            'Player 3 is in a different room. Only player 3 gets the error. No message reaches room R.'
          ],
          [
            'Leave',
            'Player 2 leaves the room and stays connected. The room code expires when the last player leaves.'
          ]
        ]
  );
  let active = $state(2);
  let frame = $derived(frames[active]);
</script>

<section class="wrap room" aria-labelledby="room-title">
  <div class="heading">
    <h2 id="room-title">{ru ? 'Как работает комната' : 'Inside a room'}</h2>
    <a class="link" href={guide('protocol', ru)}>
      {ru ? 'Протокол WebSocket' : 'WebSocket guide'}
      <ArrowRight size={16} />
    </a>
  </div>
  <div
    class="timeline"
    role="group"
    aria-label={ru ? 'Выберите действие игрока' : 'Choose a step in the room example'}
  >
    {#each steps as [label], i}
      <button aria-pressed={active === i} onclick={() => (active = i)}>
        <svg
          viewBox="0 0 15 14"
          width="30"
          height="28"
          shape-rendering="crispEdges"
          class={'player-' + frames[i].client}
          aria-hidden="true"
        >
          <path fill="#102e38" d="M3 0H13V2H15V14H0V2H3Z" />
          <path fill="currentColor" d="M4 1H12V3H14V13H1V3H4Z" />
          <path fill="white" opacity=".52" d="M3 2H11V4H3ZM1 11H13V12H1Z" />
          <path fill="#10343a" d="M4 5H14V10H4Z" />
          <path fill="#fff5be" d="M6 6H7V9H6ZM11 6H12V9H11Z" />
        </svg>
        {label}
      </button>
    {/each}
  </div>
  <div class="trace" aria-live="polite" aria-atomic="true">
    <div class="line">
      <span>
        {ru ? 'Игрок' : 'Player'}
        {frame.client}
        <ArrowRight size={14} />
        {ru ? 'Сервер' : 'Server'}
      </span>
      <code class="syntax">{@html frame.sendHtml}</code>
    </div>
    <div class="line">
      <span>
        {ru ? 'Сервер' : 'Server'}
        <ArrowRight size={14} />
        {frame.expect.event === 'message'
          ? ru
            ? 'Игроки 1 и 2'
            : 'Players 1 & 2'
          : (ru ? 'Игрок ' : 'Player ') + frame.client}
      </span>
      <code class="syntax">{@html frame.expectHtml}</code>
    </div>
    <p>{steps[active][1]}</p>
  </div>
  <a class="source" href="{repo}/blob/main/fixtures/v1/room.json">
    {ru ? 'Весь пример на GitHub' : 'View the full example on GitHub'}
    <ArrowUpRight size={15} />
  </a>
</section>

<style>
  .room {
    border-top: 1px solid var(--line);
    padding-block: clamp(42px, 5vw, 74px) clamp(54px, 6vw, 84px);
  }
  .heading,
  .timeline,
  button,
  .line,
  span,
  .source {
    display: flex;
    align-items: center;
  }
  .heading {
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
  }
  .link {
    margin-top: 0;
  }
  .timeline {
    position: relative;
    justify-content: space-between;
    margin: 40px 0 24px;
  }
  .timeline::before {
    content: '';
    position: absolute;
    border-top: 2px dashed var(--line);
    width: 100%;
    z-index: -1;
  }
  button {
    gap: 12px;
    padding: 11px clamp(8px, 2vw, 24px);
    background: var(--paper);
    font: 650 17px var(--display);
    color: var(--muted);
    border-bottom: 3px solid transparent;
  }
  button[aria-pressed='true'] {
    border-color: var(--pine);
    color: var(--pine);
  }
  button:hover {
    color: var(--pine);
  }
  .player-1 {
    color: #ef7739;
  }
  .player-2 {
    color: #42bbac;
  }
  .player-3 {
    color: #a797f5;
  }
  .trace {
    background: var(--panel, #edf3ec);
    padding: clamp(18px, 2.8vw, 35px);
    border-radius: 6px;
  }
  .line {
    gap: 12px;
    padding-bottom: 14px;
  }
  span {
    flex: 0 0 207px;
    gap: 8px;
    font: 600 15px var(--display);
    color: var(--pine);
  }
  code {
    font-size: 15px;
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
  .trace p {
    padding-top: 20px;
    margin-top: 6px;
    border-top: 1px solid var(--line);
  }
  .source {
    width: fit-content;
    gap: 4px;
    font-size: 14px;
    margin-top: 18px;
    font-weight: 650;
    color: var(--muted);
    text-decoration: none;
  }
  .source:hover {
    text-decoration: underline;
  }
  @media (max-width: 370px) {
    .timeline button {
      font-size: 11px;
      padding-inline: 1px;
    }
  }
  @media (max-width: 850px) {
    .line {
      flex-direction: column;
      align-items: start;
      gap: 8px;
    }
    span {
      flex: auto;
    }
    code {
      font-size: 13px;
    }
    .timeline {
      margin: 25px 0 18px;
    }
    .timeline::before {
      top: 24px;
    }
    button {
      flex-direction: column;
      padding: 10px 4px;
      gap: 6px;
      font-size: clamp(12px, 3.3vw, 16px);
    }
  }
</style>
