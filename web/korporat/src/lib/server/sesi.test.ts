import { beforeEach, describe, expect, test, vi } from "vitest";
import { hashSubjek } from "./subjek.ts";

const keadaan = vi.hoisted(() => ({
  cookie: undefined as string | undefined,
  sesi: new Map<string, { status: "active"; sub: string } | { status: "absent" }>(),
  bukaTokenGagal: false,
}));

vi.mock("next/headers", () => ({
  cookies: () => Promise.resolve({ get: () => (keadaan.cookie === undefined ? undefined : { value: keadaan.cookie }) }),
}));
vi.mock("next/navigation", () => ({
  redirect: (url: string) => {
    throw new Error(`REDIRECT ${url}`);
  },
}));
vi.mock("./bff.ts", () => ({
  BFF_APP: "korporat",
  getCore: () =>
    Promise.resolve({
      sessions: {
        load: (id: string) => {
          const s = keadaan.sesi.get(id);
          if (s?.status !== "active") return Promise.resolve({ status: "absent" });
          return Promise.resolve({ status: "active", session: { id, csrfToken: `csrf-${id}`, sealedTokens: `segel-${id}` } });
        },
        tokens: (session: { id: string }) => {
          if (keadaan.bukaTokenGagal) return Promise.reject(new Error("token tidak dapat dibuka"));
          const s = keadaan.sesi.get(session.id);
          return Promise.resolve({ sub: s?.status === "active" ? s.sub : "", access_token: "rahasia-akses" });
        },
      },
    }),
}));

const { wajibSesi, wajibSesiDenganSubjek } = await import("./sesi.ts");

const SUB_A = "3f1e2d4c-aaaa-4bbb-8ccc-000000000001";
const SUB_B = "3f1e2d4c-aaaa-4bbb-8ccc-000000000002";

beforeEach(() => {
  keadaan.cookie = undefined;
  keadaan.bukaTokenGagal = false;
  keadaan.sesi = new Map([
    ["sesi-a", { status: "active", sub: SUB_A }],
    ["sesi-b", { status: "active", sub: SUB_B }],
  ]);
});

// trace: review keamanan A32-T15 C-3, review kode P7 C-1, KEPUTUSAN-1083: pengikat niat dihitung server dari `sub` sesi
describe("wajibSesiDenganSubjek (server)", () => {
  test("dua sesi dengan sub berbeda → subjek berbeda; subjek = hash sub sesi itu; sub mentah tidak pernah muncul", async () => {
    keadaan.cookie = "sesi-a";
    const a = await wajibSesiDenganSubjek();
    keadaan.cookie = "sesi-b";
    const b = await wajibSesiDenganSubjek();
    expect(a.subjek).toMatch(/^[0-9a-f]{64}$/);
    expect(a.subjek).not.toBe(b.subjek);
    expect(a.subjek).toBe(hashSubjek(SUB_A));
    expect(b.subjek).toBe(hashSubjek(SUB_B));
    expect(a.csrfToken).toBe("csrf-sesi-a");
    const keluaran = JSON.stringify([a, b]);
    expect(keluaran).not.toContain(SUB_A);
    expect(keluaran).not.toContain(SUB_B);
    expect(keluaran).not.toContain("rahasia-akses");
    expect(keluaran).not.toContain("segel-");
  });

  test("sesi yang sama → subjek sama (stabil antarpermintaan, termasuk sesudah login ulang subjek yang sama)", async () => {
    keadaan.cookie = "sesi-a";
    const satu = await wajibSesiDenganSubjek();
    keadaan.sesi.set("sesi-a2", { status: "active", sub: SUB_A });
    keadaan.cookie = "sesi-a2";
    const dua = await wajibSesiDenganSubjek();
    expect(dua.subjek).toBe(satu.subjek);
    expect(dua.csrfToken).not.toBe(satu.csrfToken);
  });

  test("NEGATIF: tanpa cookie atau sesi tidak aktif → ke login, tidak pernah subjek kosong", async () => {
    await expect(wajibSesiDenganSubjek()).rejects.toThrow("REDIRECT /auth/login");
    keadaan.cookie = "sesi-tidak-ada";
    await expect(wajibSesiDenganSubjek()).rejects.toThrow("REDIRECT /auth/login");
    await expect(wajibSesi()).rejects.toThrow("REDIRECT /auth/login");
  });

  test("NEGATIF: token sesi tidak dapat dibuka → galat dilempar (error.tsx), bukan subjek kosong atau hash konstan", async () => {
    keadaan.cookie = "sesi-a";
    keadaan.bukaTokenGagal = true;
    await expect(wajibSesiDenganSubjek()).rejects.toThrow("token tidak dapat dibuka");
    // wajibSesi biasa tidak membuka token.
    expect((await wajibSesi()).csrfToken).toBe("csrf-sesi-a");
  });
});
