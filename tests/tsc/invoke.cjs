const assert = require("node:assert/strict");
global.window = global;
const { mockIPC, clearMocks } = require("@tauri-apps/api/mocks");
const { run, progressEvent } = require("./dist/client.js");

const calls = [];
const user = { id: 7, name: "Ada" };
const at = "2026-12-14T19:00:00Z";
mockIPC((cmd, args) => {
  calls.push([cmd, args]);
  if (cmd === "get_user") return user;
  if (cmd === "get_events") return [{ userId: 7, occurredAt: at }];
  if (cmd === "post-change") return at;
}, { shouldMockEvents: true });

run().then(async value => {
  assert.deepEqual(await progressEvent(), [42]);
  assert.equal(value, at);
  assert.deepEqual(calls, [
    ["get_user", { id: 7 }],
    ["get_events", {}],
    ["dispatch", { m: { kind: "Hello", data: user }, bag: { count: 1 } }],
    ["post-change", {
      user_id: 7,
      class: { "event-kind": "hTTPServer", "event-data": { "user-id": 7, type: "start", time: at } },
      invoke: { seconds: 42 }
    }]
  ]);
}).finally(clearMocks).catch(error => {
  console.error(error);
  process.exitCode = 1;
});
