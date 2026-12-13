import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { CleanupControl, CleanupLine } from "./components/CleanupControl";
import type { CleanupStatus } from "./ipc";

test("both cleanup controls show the selected download size", () => {
  for (const [model, totalBytes, size] of [
    ["gemma-4-e4b", 5_154_941_280, "5.2 GB"],
    ["gemma-4-e2b", 3_349_516_256, "3.3 GB"],
  ] as const) {
    const status: CleanupStatus = {
      model,
      state: "missing",
      totalBytes,
      doneBytes: 0,
      backend: null,
      error: null,
    };
    const props = { status, onError: () => {} };
    expect(renderToStaticMarkup(<CleanupControl {...props} />)).toContain(size);
    expect(
      renderToStaticMarkup(
        <CleanupLine {...props} enabled onToggle={() => {}} />,
      ),
    ).toContain(size);
  }
});
