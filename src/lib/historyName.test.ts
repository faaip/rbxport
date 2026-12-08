import { describe, expect, it } from "vitest";

import { composeHistoryName, historyVenues, parseHistoryName } from "./historyName";

describe("history session names", () => {
  it("puts the day, party, venue and note in one name and reads them back", () => {
    const parts = { party: "Klubnacht", venue: "Tresor", note: "b2b with Selma" };
    const name = composeHistoryName("2026-12-06", parts);
    expect(name).toBe("2026-12-06 Klubnacht @ Tresor · b2b with Selma");
    expect(parseHistoryName(name)).toEqual({ ...parts, prefix: null, custom: false });
    expect(parseHistoryName(`${name} (1)`)).toEqual({ ...parts, prefix: null, custom: false });
  });

  it("leaves out what is empty", () => {
    const cases: [{ party: string; venue: string; note: string }, string][] = [
      [{ party: "Klubnacht", venue: "", note: "" }, "2026-12-06 Klubnacht"],
      [{ party: "", venue: "Tresor", note: "" }, "2026-12-06 @ Tresor"],
      [{ party: "", venue: "", note: "b2b" }, "2026-12-06 · b2b"],
      [{ party: " Klubnacht ", venue: " Tresor ", note: "" }, "2026-12-06 Klubnacht @ Tresor"],
    ];
    for (const [parts, name] of cases) {
      expect(composeHistoryName("2026-12-06", parts)).toBe(name);
      expect(parseHistoryName(name)).toEqual({ party: parts.party.trim(), venue: parts.venue.trim(), note: parts.note.trim(), prefix: null, custom: false });
    }
  });

  it("falls back to the default name, keeping its prefix", () => {
    const none = { party: "", venue: "", note: "" };
    expect(composeHistoryName("2026-12-06", none)).toBe("USB HISTORY 2026-12-06");
    for (const prefix of ["USB HISTORY", "HISTORY", "LINK HISTORY"]) {
      const parsed = parseHistoryName(`${prefix} 2026-11-28 (2)`);
      expect(parsed).toEqual({ ...none, prefix, custom: false });
      expect(composeHistoryName("2026-12-01", parsed, parsed.prefix ?? undefined)).toBe(`${prefix} 2026-12-01`);
    }
  });

  it("takes a name of another shape as the party", () => {
    expect(parseHistoryName("Warm-up set")).toEqual({ party: "Warm-up set", venue: "", note: "", prefix: null, custom: true });
    expect(parseHistoryName("HISTORY 001 (USB a310e9)").party).toBe("HISTORY 001 (USB a310e9)");
    expect(parseHistoryName("2026-12-06").custom).toBe(true);
  });

  it("suggests the venues used, most used first", () => {
    const names = ["2026-12-06 A @ Tresor", "2026-11-01 @ Berghain", "2026-10-01 B @ Tresor · x", "HISTORY 2026-09-01"];
    const nodes = [...names.map(name => ({ kind: "history" as const, name })), { kind: "playlist" as const, name: "2026-01-01 @ Not a venue" }];
    expect(historyVenues(nodes)).toEqual(["Tresor", "Berghain"]);
  });
});
