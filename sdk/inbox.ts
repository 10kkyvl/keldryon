// One instance per authenticated session. Recreate it when the user changes.
import { RpcError, type Client, type Output } from "./index.ts";

type Message = Output<"notification.list">["notifications"][number];
type InboxClient = Client<"notification.wait" | "notification.list" | "notification.ack">;

export class Inbox {
  #client: InboxClient;
  #cursor: number;
  #waiting = false;
  #closed = false;

  constructor(client: InboxClient, after = 0) {
    if (!Number.isSafeInteger(after) || after < 0) throw new RpcError(0, "invalid_input");
    this.#client = client;
    this.#cursor = after;
  }

  get cursor() { return this.#cursor; }
  close() { this.#closed = true; }

  /** A reset replaces the displayed list. An ordinary page appends new IDs. */
  async next(): Promise<{ reset: boolean; events: Message[] }> {
    this.#check();
    if (this.#waiting) throw new RpcError(0, "busy");
    this.#waiting = true;
    try {
      const page = await this.#client.call("notification.wait", { after: this.#cursor });
      this.#check();
      if (page.reset) {
        const state = await this.#client.call("notification.list", {});
        this.#check();
        this.#cursor = state.notifications[0]?.id ?? 0;
        return { reset: true, events: state.notifications.reverse() };
      }
      this.#cursor = page.cursor;
      return { reset: false, events: page.events };
    } finally {
      this.#waiting = false;
    }
  }

  acknowledge(id: number) {
    this.#check();
    return this.#client.call("notification.ack", { id });
  }

  #check() {
    if (this.#closed) throw new RpcError(0, "closed");
  }
}
