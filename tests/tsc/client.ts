import type { Channel } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { dispatch, fetchReport, getEvents, getUser, inspectTree, postChange, watch } from "./generated/client/commands";
import type { Change, DownloadProgress, Entry, Event, Outcome, Payload, Record, Row, Timestamp, User, ValueTree, WatchOnEventChannelType } from "./generated/models/types";

export async function progressEvent() {
  const received: number[] = [];
  const unlisten = await listen<DownloadProgress>("download-progress", ({ payload }) => {
    if (payload.state.kind === "Running") received.push(payload.state.percent);
  });
  try {
    await emit<DownloadProgress>("download-progress", {
      jobId: 7, state: { kind: "Running", percent: 42 }
    });
  } finally {
    unlisten();
  }
  return received;
}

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
  // @ts-expect-error A running download needs a percentage.
  const incomplete: DownloadProgress = { jobId: 7, state: { kind: "Running" } };
  void incomplete;
  const ping: Change = { "event-kind": "special \"event\"" };
  const result: Promise<string> = postChange(7, ping, local);
  // @ts-expect-error Only the application's Timestamp has a seconds field.
  postChange(7, change, at);
  // @ts-expect-error Jiff serializes to a string.
  const invalid: Promise<Timestamp> = result;
  return invalid;
}

export function reports() {
  const row: Row<string> = {
    data: "ok",
    meta: { data: { id: 1, name: "Ada" }, next: null },
    status: { Ok: 200 },
    done: null,
    report: { kind: "message", code: 42, label: "ok" }
  };
  const events: Outcome[] = ["Done", { Other: [123] }, "custom"];
  const results: Promise<Row<string>>[] = events.map(event => fetchReport(event));
  // @ts-expect-error The Rust default type parameter is User.
  row.meta.next = { data: "invalid", next: null };
  return results;
}

export function inspect() {
  const tree: ValueTree = { a: "text", b: { nested: "value" } };
  const payloads: Payload[] = [{ kind: "Empty" }, { kind: "Count", n: 1 }];
  const entries: Entry[] = [[1, true], [2, "a", false]];
  const calls: Promise<Payload>[] = entries.map(entry => inspectTree(tree, entry));
  // @ts-expect-error An omitted tuple field shifts later values to the left.
  inspectTree(tree, [3, null, true]);
  return { payloads, calls };
}
