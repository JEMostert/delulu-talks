import { expect, test } from "bun:test";
import { meterLevel } from "./helpers";
import { showsMicrophone, watchLevel } from "./useMicLevel";

test("the setup step does not trigger device scans on unrelated pages", () => {
  for (const page of [
    "Assistant",
    "Tasks",
    "Computer",
    "Vocabulary",
    "Voice",
    "Delulu FM",
    "Settings",
    "Models",
  ] as const) {
    expect(showsMicrophone(page, "idle", 0)).toBe(false);
  }
  expect(showsMicrophone("Dictate", "needsSetup", 0)).toBe(true);
  expect(showsMicrophone("Dictate", "needsSetup", 1)).toBe(false);
  expect(showsMicrophone("Dictate", "needsSetup", 2)).toBe(false);
  expect(showsMicrophone("Dictate", "idle", 2)).toBe(true);
  expect(showsMicrophone("Dictate", "recording", 0)).toBe(true);
});

test("meter keeps every sample and drops late callbacks even while listener registration is pending", async () => {
  const values: number[] = [];
  let sample!: (n: number) => void;
  let registered!: (off: () => void) => void;
  const removed = new Promise<void>((resolve) => {
    const cancel = watchLevel(
      (level) => values.push(level),
      (message) => {
        throw new Error(message);
      },
      (receive) => {
        sample = receive;
        return new Promise((off) => {
          registered = off;
        });
      },
    );
    for (let i = 0; i < 40; i++) sample(i % 2 ? 0.1 : 0.01);
    cancel();
    sample(0);
    registered(resolve);
  });
  await removed;
  expect(values).toEqual(
    Array.from({ length: 40 }, (_, i) => meterLevel(i % 2 ? 0.1 : 0.01)),
  );
});

test("a stale listener registration error cannot replace the next page’s notice", async () => {
  const errors: string[] = [];
  const fail = async () => {
    throw new Error("Microphone unavailable");
  };
  const attach = () =>
    watchLevel(
      () => {},
      (message) => errors.push(message),
      fail,
    );
  attach()();
  const cancel = attach();
  await Promise.resolve();
  cancel();
  expect(errors).toEqual(["Error: Microphone unavailable"]);
});
