import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import umbrielApproval from "../integrations/pi/umbriel-approval.ts";

const SCREENSHOT = "mcp__umbriel__screenshot";
const RECORDING = "mcp__umbriel__start_recording";
const questionSentByTheServer = (name) =>
  readFileSync(new URL(`./fixtures/${name}_question.txt`, import.meta.url), "utf8").trimEnd();
const SCREENSHOT_QUESTION = questionSentByTheServer("screenshot");
const RECORDING_QUESTION = questionSentByTheServer("recording");

function dialog(picks, hasUI = true) {
  const handlers = { tool_result: [], tool_call: [] };
  umbrielApproval({ on: (event, handler) => handlers[event].push(handler) });
  const shown = [];
  const ctx = {
    hasUI,
    ui: {
      select: async (title, options) => {
        shown.push({ title, options });
        return options[picks.shift()];
      },
    },
  };
  const run = async (kind, event) => {
    for (const handler of handlers[kind]) {
      const answer = await handler(event, ctx);
      if (answer) return answer;
    }
  };
  return {
    shown,
    result: (toolName, text) => run("tool_result", { toolName, isError: false, content: [{ type: "text", text }] }),
    call: (toolName, input) => run("tool_call", { toolName, input }),
  };
}

test("the picked window is passed on, even when its title imitates a choice", async () => {
  const pi = dialog([2]);
  const answer = await pi.result(SCREENSHOT, SCREENSHOT_QUESTION);
  assert.equal(pi.shown[0].options.length, 4);
  assert.match(answer.content[0].text, /call screenshot again right away with \{"window_id":"real"\}/);
});

test("the whole screen needs no arguments", async () => {
  const answer = await dialog([0]).result(SCREENSHOT, SCREENSHOT_QUESTION);
  assert.match(answer.content[0].text, /with no output or window_id/);
});

test("a recording also asks how long", async () => {
  const pi = dialog([0, 1]);
  const answer = await pi.result(RECORDING, RECORDING_QUESTION);
  assert.equal(pi.shown.length, 2);
  assert.match(answer.content[0].text, /\{"output":"DP-1","duration_seconds":60\}/);
});

test("closing either question captures nothing", async () => {
  for (const picks of [[], [0]]) {
    const answer = await dialog(picks).result(RECORDING, RECORDING_QUESTION);
    assert.equal(answer.isError, true);
    assert.match(answer.content[0].text, /nothing was captured/);
  }
});

test("ordinary answers and sessions without a dialog are left alone", async () => {
  assert.equal(await dialog([0]).result(SCREENSHOT, "Captured DP-1"), undefined);
  assert.equal(await dialog([0]).result("mcp__other__screenshot", SCREENSHOT_QUESTION), undefined);
  assert.equal(await dialog([0], false).result(SCREENSHOT, SCREENSHOT_QUESTION), undefined);
});

test("starting a program is still asked, and declining blocks it", async () => {
  const held = 'Nothing was started yet.\n\n  kitty\n\nOnly after they agree, call confirm_launch with confirmation "ab12".';
  for (const [pick, blocked] of [[0, undefined], [2, true]]) {
    const pi = dialog([pick]);
    await pi.result("mcp__umbriel__launch_app", held);
    const answer = await pi.call("mcp__umbriel__confirm_launch", { confirmation: "ab12" });
    assert.equal(answer?.block, blocked);
    assert.match(pi.shown[0].title, /kitty/);
  }
});
