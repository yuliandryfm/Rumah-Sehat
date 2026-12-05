import { describe, expect, test } from "vitest";
import { hashSubjek } from "../server/subjek.ts";
import { KUNCI_NIAT, UMUR_NIAT_MS, ambilNiat, hapusNiat, simpanNiat, type PenyimpananNiat } from "./niat.ts";

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const SUBJEK = hashSubjek("sub-hr-a");
const SUBJEK_LAIN = hashSubjek("sub-hr-b");
const T0 = 1_800_000_000_000;

function penyimpanan(awal: Record<string, string> = {}): PenyimpananNiat & { isi: Map<string, string> } {
  const isi = new Map(Object.entries(awal));
  return {
    isi,
    getItem: (k) => isi.get(k) ?? null,
    setItem: (k, v) => {
      isi.set(k, v);
    },
    removeItem: (k) => {
      isi.delete(k);
    },
  };
}

const mentah = (o: Record<string, unknown>) => penyimpanan({ [KUNCI_NIAT]: JSON.stringify(o) });
const niatSah = { request_id: ID, response: "confirm", kedaluwarsa: T0 + UMUR_NIAT_MS, subjek: SUBJEK };

// trace: rancangan A32-T15 K-04, review keamanan S-07 dan C-3 (KEPUTUSAN-1083)
describe("niat jawaban rekan (sessionStorage)", () => {
  test("disimpan dengan kedaluwarsa 5 menit dan hash subjek; dibaca sekali lalu dihapus", () => {
    const p = penyimpanan();
    simpanNiat(p, { request_id: ID, response: "reject", subjek: SUBJEK }, T0);
    expect(JSON.parse(p.isi.get(KUNCI_NIAT) ?? "")).toEqual({ request_id: ID, response: "reject", kedaluwarsa: T0 + 300_000, subjek: SUBJEK });
    expect(ambilNiat(p, SUBJEK, T0 + 1_000)).toEqual({ request_id: ID, response: "reject", kedaluwarsa: T0 + 300_000, subjek: SUBJEK });
    expect(p.isi.has(KUNCI_NIAT)).toBe(false);
    expect(ambilNiat(p, SUBJEK, T0 + 1_000)).toBeNull();
  });

  test("NEGATIF C-3: niat milik subjek lain dibuang (null) dan dihapus", () => {
    const p = mentah(niatSah);
    expect(ambilNiat(p, SUBJEK_LAIN, T0)).toBeNull();
    expect(p.isi.size).toBe(0);
  });

  test("NEGATIF C-3: subjek sesi kosong atau bukan hash (mis. sesi tanpa subjek) tidak pernah cocok", () => {
    expect(ambilNiat(mentah(niatSah), "", T0)).toBeNull();
    expect(ambilNiat(mentah({ ...niatSah, subjek: "" }), "", T0)).toBeNull();
    expect(ambilNiat(mentah({ ...niatSah, subjek: "sub-hr-a" }), "sub-hr-a", T0)).toBeNull();
  });

  test("NEGATIF: kedaluwarsa (5 menit + 1 detik) dibuang; kedaluwarsa lebih jauh dari 5 menit ke depan juga dibuang", () => {
    const p = penyimpanan();
    simpanNiat(p, { request_id: ID, response: "confirm", subjek: SUBJEK }, T0);
    expect(ambilNiat(p, SUBJEK, T0 + UMUR_NIAT_MS + 1_000)).toBeNull();
    expect(p.isi.size).toBe(0);
    expect(ambilNiat(mentah({ ...niatSah, kedaluwarsa: T0 + UMUR_NIAT_MS + 1 }), SUBJEK, T0)).toBeNull();
    expect(ambilNiat(mentah({ ...niatSah, kedaluwarsa: T0 }), SUBJEK, T0)).toBeNull();
  });

  test.each([
    ["kunci tambahan", { ...niatSah, auto: true }],
    ["kunci kurang", { request_id: ID, response: "confirm", kedaluwarsa: T0 + 1_000 }],
    ["request_id bukan UUID", { ...niatSah, request_id: "../../v1/x" }],
    ["response lain", { ...niatSah, response: "approve" }],
    ["kedaluwarsa teks", { ...niatSah, kedaluwarsa: String(T0 + 1_000) }],
    ["kedaluwarsa pecahan", { ...niatSah, kedaluwarsa: T0 + 1_000.5 }],
    ["subjek bukan teks", { ...niatSah, subjek: 1 }],
  ])("NEGATIF S-07 skema ketat: %s → dibuang dan dihapus", (_n, o) => {
    const p = mentah(o);
    expect(ambilNiat(p, SUBJEK, T0)).toBeNull();
    expect(p.isi.size).toBe(0);
  });

  test("NEGATIF: JSON rusak, array, atau null → dibuang dan dihapus", () => {
    for (const isi of ["{", "[]", "null", '"teks"']) {
      const p = penyimpanan({ [KUNCI_NIAT]: isi });
      expect(ambilNiat(p, SUBJEK, T0)).toBeNull();
      expect(p.isi.size).toBe(0);
    }
  });

  test("penyimpanan tidak tersedia atau melempar: tanpa niat, tanpa galat", () => {
    const rusak: PenyimpananNiat = {
      getItem: () => {
        throw new Error("SecurityError");
      },
      setItem: () => {
        throw new Error("QuotaExceededError");
      },
      removeItem: () => {
        throw new Error("SecurityError");
      },
    };
    expect(() => {
      simpanNiat(rusak, { request_id: ID, response: "confirm", subjek: SUBJEK }, T0);
    }).not.toThrow();
    expect(ambilNiat(rusak, SUBJEK, T0)).toBeNull();
    expect(() => {
      hapusNiat(rusak);
    }).not.toThrow();
    expect(ambilNiat(null, SUBJEK, T0)).toBeNull();
  });
});

describe("hash subjek (server)", () => {
  test("heksadesimal 64 karakter, stabil per subjek, berbeda antarsubjek, tidak memuat subjek mentah", () => {
    expect(hashSubjek("sub-hr-a")).toMatch(/^[0-9a-f]{64}$/);
    expect(hashSubjek("sub-hr-a")).toBe(SUBJEK);
    expect(hashSubjek("sub-hr-b")).not.toBe(SUBJEK);
    expect(SUBJEK).not.toContain("sub-hr-a");
  });
});
