import type { Channel } from "@tauri-apps/api/core";
import { dispatch, getEvents, getUser, postChange, watch } from "./generated/client/commands";
import type { Change, Event, Record, Timestamp, User, WatchOnEventChannelType } from "./generated/models/types";

const at = "2026-12-14T19:00:00Z";
const local: Timestamp = { seconds: 42 };
const change: Change = {
  "event-kind": "hTTPServer",
  "event-data": { "user-id": 7, type: "start", time: at }
};

export async function run(): Promise<string> {
  const user: User = await getUser(7);
  const events: Event[] = await getEvents();
  await dispatch({ kind: "Hello", data: user }, { count: events.length });
  return postChange(7, change, local);
}

export function subscribe(channel: Channel<WatchOnEventChannelType>) {
  const record: Record<string> = { items: { name: "test" }, handle: channel };
  return watch(record, channel);
}

export function checkTypes() {
  const ping: Change = { "event-kind": "special \"event\"" };
  const result: Promise<string> = postChange(7, ping, local);
  // @ts-expect-error Only the application's Timestamp has a seconds field.
  postChange(7, change, at);
  // @ts-expect-error Jiff serializes to a string.
  const invalid: Promise<Timestamp> = result;
}
