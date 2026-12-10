import { describe, expect, it } from "vitest";
import { createMockNotion, looksLikeToken } from "@/lib/notionApi";

describe("Notion integration", () => {
  it("recognises integration secrets before sending anything", () => {
    expect(looksLikeToken("ntn_0123456789abcdefghijkl")).toBe(true);
    expect(looksLikeToken("  secret_0123456789abcdefghij \n")).toBe(true);
    expect(looksLikeToken("ntn_court")).toBe(false);
    expect(looksLikeToken("ntn_0123456789 abcdefghijkl")).toBe(false);
    expect(looksLikeToken("mot de passe")).toBe(false);
  });

  it("connects, needs a parent page, then updates the same page", async () => {
    const api = createMockNotion();
    await expect(api.exportSummary("tr-1", "fr", true)).rejects.toBeTruthy();
    await expect(api.connect("nope")).rejects.toBeTruthy();
    const status = await api.connect("ntn_0123456789abcdefghijkl");
    expect(status.connected).toBe(true);
    await expect(api.exportSummary("tr-1", "fr", true)).rejects.toMatch(/page Notion/);

    const [page] = await api.search("réunion");
    expect(page?.title).toBe("Comptes rendus de réunion");
    if (page) await api.setParent(page);
    const first = await api.exportSummary("tr-1", "fr", true);
    const second = await api.exportSummary("tr-1", "fr", true);
    expect(first.updated).toBe(false);
    expect(second.updated).toBe(true);
    expect(second.page_id).toBe(first.page_id);

    expect((await api.disconnect()).connected).toBe(false);
  });
});
