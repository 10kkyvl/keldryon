export function upgrade(port: number | string, ticket: string, version?: 1 | 2, after?: number): {
  socket: WebSocket;
  status(): number | undefined;
  destroy(): void;
};
export function arenaUpgrade(port: number | string, token: string, match?: number): ReturnType<typeof upgrade>;
