import { afterEach, beforeEach, expect, test } from "bun:test";
import { mockIPC } from "@tauri-apps/api/mocks";
import { VoicePlayer } from "./Voice";

class TestAudio {
  static instances: TestAudio[] = [];
  constructor() {
    TestAudio.instances.push(this);
  }
  src = "";
  paused = true;
  volume = 0;
  playbackRate = 0;
  onended?: () => void;
  onerror?: () => void;
  async play() {
    this.paused = false;
  }
  pause() {
    this.paused = true;
  }
  removeAttribute() {
    this.src = "";
  }
  load() {}
}

const sample = {
  text: "--lang en\nHallo, 'wereld'!",
  voice: "M5",
  lang: "nl",
} as const;

beforeEach(() => {
  TestAudio.instances = [];
  Object.assign(globalThis, { window: {}, Audio: TestAudio });
});
afterEach(() => {
  Reflect.deleteProperty(globalThis, "window");
  Reflect.deleteProperty(globalThis, "Audio");
});

test("stopping while preparing ignores the late WAV and keeps the new sample", async () => {
  const calls: unknown[] = [];
  let release!: (wav: ArrayBuffer) => void;
  const waiting = new Promise<ArrayBuffer>((resolve) => (release = resolve));
  mockIPC((command, args) => {
    calls.push([command, args]);
    return calls.length === 1 ? waiting : new ArrayBuffer(16);
  });
  const phases: string[] = [];
  const player = new VoicePlayer((phase) => phases.push(phase));
  const pending = player.play(sample);
  player.stop();
  await player.play({ ...sample, voice: "F2" });
  release(new ArrayBuffer(16));
  await pending;
  expect(calls).toEqual([
    ["preview_voice", { ...sample, id: expect.any(Number) }],
    ["stop_voice_preview", { id: expect.any(Number) }],
    ["preview_voice", { ...sample, voice: "F2", id: expect.any(Number) }],
  ]);
  const ids = (calls as [string, { id: number }][]).map(([, args]) => args.id);
  expect(ids[0]).toBe(ids[1]);
  expect(ids[2]).toBeGreaterThan(ids[0]);
  expect(phases).toEqual(["preparing", "idle", "preparing", "playing"]);
  expect(TestAudio.instances.length).toBe(1);
  player.stop();
  expect(TestAudio.instances[0].paused).toBe(true);
  expect(TestAudio.instances[0].src).toBe("");
});

test("speed and volume apply before and during playback, ending frees the audio", async () => {
  mockIPC(() => new ArrayBuffer(16));
  const phases: string[] = [];
  const player = new VoicePlayer((phase) => phases.push(phase));
  player.adjust(1.25, 0.3);
  await player.play(sample);
  const audio = TestAudio.instances[0];
  expect(audio.playbackRate).toBe(1.25);
  expect(audio.volume).toBe(0.3);
  player.adjust(0.85, 0.55);
  expect(audio.playbackRate).toBe(0.85);
  expect(audio.volume).toBe(0.55);
  audio.onended?.();
  expect(phases).toEqual(["preparing", "playing", "idle"]);
  expect(audio.src).toBe("");
  expect(audio.paused).toBe(true);
});

test("generation and playback errors reset the control and allow retry", async () => {
  const errors: string[] = [];
  const player = new VoicePlayer((phase, error) => {
    if (error) errors.push(phase + " " + error);
  });
  mockIPC((cmd) => {
    if (cmd === "preview_voice") throw "Missing model";
  });
  await player.play(sample);
  expect(errors[0]).toBe("idle Missing model");
  mockIPC(() => new ArrayBuffer(16));
  await player.play(sample);
  TestAudio.instances[0].onerror?.();
  expect(errors[1]).toContain("idle Could not play");
  expect(TestAudio.instances[0].paused).toBe(true);
});
