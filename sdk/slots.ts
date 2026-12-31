// Example schema for player-editable preferences. Each part has its own version.
import type { Input, Json, playerClient } from "./index.ts";

export type SlotData = {
  position: { x: number; y: number };
  appearance: string;
  layout: string[];
};

export type LoadedSlot = {
  ownerId: number;
  slot: string;
  data: SlotData;
  versions: [number, number, number];
};

const parts = ["position", "appearance", "layout"] as const;

function names(slot: string): string[] {
  if (!/^[a-zA-Z0-9_-]{1,32}$/.test(slot)) throw new Error("Invalid slot name");
  return parts.map(part => `slot.${slot}.${part}`);
}

// Build once and retain the entire request across retries, including its ID.
export function prepareSlot(
  ownerId: number, slot: string, data: SlotData, previous?: LoadedSlot,
): Input<"object.batch"> {
  if (previous && (previous.slot !== slot || previous.ownerId !== ownerId)) {
    throw new Error("Different slot or owner");
  }
  const keys = names(slot);
  const { x, y } = data.position;
  const values: Json[] = [{ x, y }, data.appearance, [...data.layout]];
  return {
    request_id: crypto.randomUUID().replaceAll("-", ""),
    puts: keys.map((name, i) => ({
      name, owner_id: ownerId, version: previous?.versions[i] ?? 0,
      data: values[i]!, public_read: false,
    })),
  };
}

export async function loadSlot(
  client: ReturnType<typeof playerClient>, ownerId: number, slot: string,
): Promise<LoadedSlot> {
  const keys = names(slot);
  const { items } = await client.call("object.get_many", { owner_id: ownerId, names: keys });
  const [position, appearance, layout] = items;
  if (!position || !appearance || !layout || items.length !== parts.length ||
      items.some((item, i) => item.owner_id !== ownerId || item.name !== keys[i] ||
        item.public_read || !Number.isSafeInteger(item.version) || item.version <= 0)) {
    throw new Error("Invalid slot records");
  }
  const point = position.data;
  if (!point || typeof point !== "object" || Array.isArray(point) ||
      typeof point.x !== "number" || typeof point.y !== "number" ||
      typeof appearance.data !== "string" || !Array.isArray(layout.data) ||
      !layout.data.every((v): v is string => typeof v === "string")) {
    throw new Error("Invalid slot contents");
  }
  return {
    ownerId, slot,
    data: { position: { x: point.x, y: point.y }, appearance: appearance.data, layout: layout.data },
    versions: [position.version, appearance.version, layout.version],
  };
}
