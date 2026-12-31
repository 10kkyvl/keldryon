export function upgrade(port: number, ticket: string): {
  socket: WebSocket;
  rejected(): boolean;
  destroy(): void;
};
