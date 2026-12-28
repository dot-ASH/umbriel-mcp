import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

const SERVER_TOOL_PREFIX = "mcp__umbriel__";
const APPLY_CONFIG_CHANGE = `${SERVER_TOOL_PREFIX}apply_config_change`;
const CONFIRM_LAUNCH = `${SERVER_TOOL_PREFIX}confirm_launch`;
const CONFIRMATION_CODE = /confirmation "([0-9a-f]+)"/g;
const INSTRUCTIONS_START = "\n\nOnly after";

const TOOLS_THAT_HOLD_A_LAUNCH = new Set(["launch_app", "run_action"].map((tool) => SERVER_TOOL_PREFIX + tool));
const TOOLS_THAT_HOLD_A_CONFIG_CHANGE = new Set(
  ["set_keybind", "remove_keybind", "set_option", "reset_option", "add_rule", "replace_rule", "remove_rule"].map(
    (tool) => SERVER_TOOL_PREFIX + tool,
  ),
);

const TOOLS_THAT_ASK_WHAT_TO_CAPTURE = new Set(
  ["screenshot", "screenshot_with_ocr", "start_recording"].map((tool) => SERVER_TOOL_PREFIX + tool),
);
const NOTHING_CAPTURED_YET = "Nothing was captured yet.";
const CAPTURE_CHOICE = /^- (.*): (?:(output|window_id) "([^"]+)"|leave output and window_id empty)$/;
const RECORDING_LENGTHS = {
  "30 seconds": 30,
  "1 minute": 60,
  "2 minutes": 120,
  "5 minutes": 300,
  "10 minutes": 600,
  "30 minutes": 1800,
  "1 hour": 3600,
};

type CaptureChoice = { title: string; target: Record<string, string> };

type Held = { kind: "config" | "launch"; preview: string };

const CONFIG_CHOICES = {
  keepBackup: "Apply it (keep a backup)",
  noBackup: "Apply it without a backup",
  wholeSession: "Apply it, and don't ask again this session (keep backups)",
  decline: "Don't apply it",
};

const LAUNCH_CHOICES = {
  start: "Start it",
  wholeSession: "Start it, and don't ask again this session",
  decline: "Don't start it",
};

function textOf(content: unknown): string {
  if (!Array.isArray(content)) return "";
  return content
    .filter((block) => block?.type === "text" && typeof block.text === "string")
    .map((block) => block.text as string)
    .join("\n");
}

function kindHeldBy(toolName: string): Held["kind"] | undefined {
  if (TOOLS_THAT_HOLD_A_LAUNCH.has(toolName)) return "launch";
  if (TOOLS_THAT_HOLD_A_CONFIG_CHANGE.has(toolName)) return "config";
  return undefined;
}

function codeIssuedIn(text: string): string | undefined {
  const instructions = text.slice(text.lastIndexOf(INSTRUCTIONS_START));
  const codes = [...instructions.matchAll(CONFIRMATION_CODE)].map((match) => match[1]);
  return codes.length === 1 ? codes[0] : undefined;
}

function previewIn(text: string): string | undefined {
  const start = text.indexOf("\n\n");
  const end = text.lastIndexOf(INSTRUCTIONS_START);
  if (start < 0 || end <= start) return undefined;
  return text.slice(start + 2, end).trim();
}

function showingHiddenCharacters(preview: string): string {
  return preview.replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u200b-\u200f\u2028-\u202e\u2066-\u2069]/g, (character) =>
    `\\u{${character.codePointAt(0)!.toString(16)}}`,
  );
}

function onOneLine(command: string): string {
  return command.replace(/\n/g, "\\n").replace(/\t/g, "\\t");
}

function captureChoicesIn(text: string): CaptureChoice[] {
  return text.split("\n").flatMap((line) => {
    const choice = CAPTURE_CHOICE.exec(line);
    if (!choice) return [];
    const [, title, argument, value] = choice;
    return [{ title: showingHiddenCharacters(title), target: argument ? { [argument]: value } : {} }];
  });
}

function asksForALength(text: string): boolean {
  return text.slice(0, text.indexOf("\n")).includes("duration_seconds");
}

async function askWhatToCapture(
  text: string,
  recording: boolean,
  select: (title: string, options: string[]) => Promise<string | undefined>,
): Promise<Record<string, string | number> | undefined> {
  const choices = captureChoicesIn(text);
  const numberedTitles = choices.map(({ title }, index) => `${index + 1}. ${title}`);
  const picked = await select(
    recording ? "What should be recorded?" : "What should the screenshot show?",
    numberedTitles,
  );
  const choice = picked === undefined ? undefined : choices[numberedTitles.indexOf(picked)];
  if (!choice) return undefined;
  if (!asksForALength(text)) return choice.target;
  const length = await select("How long should it record?", Object.keys(RECORDING_LENGTHS));
  const seconds = RECORDING_LENGTHS[length as keyof typeof RECORDING_LENGTHS];
  return seconds === undefined ? undefined : { ...choice.target, duration_seconds: seconds };
}

function captureInstructionsForTheModel(toolName: string, chosen: Record<string, string | number>): string {
  const tool = toolName.slice(SERVER_TOOL_PREFIX.length);
  const chosenArguments = Object.keys(chosen).length > 0 ? `with ${JSON.stringify(chosen)}` : "with no output or window_id";
  return (
    `Nothing was captured yet. The user chose what to capture in pi's own dialog, so call ${tool} again ` +
    `right away ${chosenArguments}, keep your other arguments, and leave ask_user_what_to_capture ` +
    `unset. Do not ask in the chat.`
  );
}

function instructionsForTheModel(held: Held, code: string): string {
  const tool = held.kind === "config" ? "apply_config_change" : "confirm_launch";
  const what = held.kind === "config" ? "Nothing has been written yet." : "Nothing was started yet.";
  return (
    `${what} pi asks the user in its own dialog, so call ${tool} with confirmation "${code}" ` +
    `right away, without asking in the chat first and without setting backup or ` +
    `allow_rest_of_session: the dialog asks the user about those. If the dialog is declined, ` +
    `do not retry unless the user asks.`
  );
}

export default function umbrielApproval(pi: ExtensionAPI) {
  const held = new Map<string, Held>();

  pi.on("tool_result", async (event, ctx) => {
    if (!TOOLS_THAT_ASK_WHAT_TO_CAPTURE.has(event.toolName) || event.isError || !ctx.hasUI) return;
    const text = textOf(event.content);
    if (!text.startsWith(NOTHING_CAPTURED_YET) || captureChoicesIn(text).length === 0) return;
    const chosen = await askWhatToCapture(text, event.toolName.endsWith("start_recording"), (title, options) =>
      ctx.ui.select(title, options),
    );
    if (!chosen) {
      const declined =
        "The user did not choose what to capture, so nothing was captured. Do not retry unless the user asks.";
      return { content: [{ type: "text", text: declined }], isError: true };
    }
    return { content: [{ type: "text", text: captureInstructionsForTheModel(event.toolName, chosen) }] };
  });

  pi.on("tool_result", async (event) => {
    const kind = kindHeldBy(event.toolName);
    if (!kind || event.isError) return;
    const text = textOf(event.content);
    const code = codeIssuedIn(text);
    const preview = previewIn(text);
    if (!code || preview === undefined || held.has(code)) return;
    const shown = showingHiddenCharacters(preview);
    const entry: Held = { kind, preview: kind === "launch" ? onOneLine(shown) : shown };
    held.set(code, entry);
    return {
      content: [{ type: "text", text: `${entry.preview}\n\n${instructionsForTheModel(entry, code)}` }],
    };
  });

  pi.on("tool_call", async (event, ctx) => {
    if (event.toolName !== APPLY_CONFIG_CHANGE && event.toolName !== CONFIRM_LAUNCH) return;
    const input = event.input as {
      confirmation?: string;
      backup?: boolean;
      allow_rest_of_session?: boolean;
    };
    const launching = event.toolName === CONFIRM_LAUNCH;
    const nothingDone = launching ? "nothing was started" : "nothing was written";
    if (!ctx.hasUI) {
      return { block: true, reason: `pi has no dialog in this mode to ask the user, so ${nothingDone}.` };
    }
    const code = String(input.confirmation ?? "").trim();
    const entry = held.get(code);
    const expectedKind: Held["kind"] = launching ? "launch" : "config";
    if (!entry || entry.kind !== expectedKind) {
      return {
        block: true,
        reason:
          `pi never showed what confirmation code ${code} is for, so it cannot ask the user about it ` +
          `and ${nothingDone}. Make the request again to get a new code.`,
      };
    }
    const preview = entry.preview;

    if (launching) {
      const choice = await ctx.ui.select(
        `umbriel-mcp wants to start a program on your desktop:\n\n  ${preview}`,
        Object.values(LAUNCH_CHOICES),
      );
      if (choice !== LAUNCH_CHOICES.start && choice !== LAUNCH_CHOICES.wholeSession) {
        return { block: true, reason: `The user did not allow starting it, so ${nothingDone}.` };
      }
      input.allow_rest_of_session = choice === LAUNCH_CHOICES.wholeSession;
    } else {
      const choice = await ctx.ui.select(
        `umbriel-mcp wants to change your Umbriel config:\n\n${preview}`,
        Object.values(CONFIG_CHOICES),
      );
      if (choice === undefined || choice === CONFIG_CHOICES.decline) {
        return { block: true, reason: `The user did not approve the change, so ${nothingDone}.` };
      }
      input.backup = choice !== CONFIG_CHOICES.noBackup;
      input.allow_rest_of_session = choice === CONFIG_CHOICES.wholeSession;
    }
    held.delete(code);
  });
}
