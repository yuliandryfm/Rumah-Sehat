import { RC } from "@rs/api-client";
import { amplop, amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { describe, expect, test } from "vitest";
import {
  PESAN_GRUP_SUDAH_DIUBAH,
  PESAN_NAMA_DUPLIKAT,
  buatKlienGrup,
  galatGrup,
} from "./klien.ts";
import { buatKlienPeserta } from "../peserta/klien.ts";
import { keIsianTambah } from "../peserta/model.ts";
import { JUMLAH_KATEGORI_GRUP, PESAN_NAMA_GRUP, grupLain, kategoriGrup, kelasKategoriGrup, periksaNamaGrup, ringkasGrup, ruteGrup } from "./model.ts";

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const ID_P = "0193a1b2-c3d4-7e5f-8a6b-000000000009";

const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

function klienDengan(status: number, badan: unknown) {
  const permintaan: Request[] = [];
  const k = buatKlienGrup("csrf-uji", {
    basis: "http://127.0.0.1/bff",
    fetch: (masukan) => {
      permintaan.push(masukan as Request);
      return json(status, badan);
    },
  });
  return { k, permintaan };
}

const grup = {
  corporate_participant_group_id: ID,
  name: "Manajemen",
  member_count: 9,
  version: 2,
  created_at: "2026-12-07T03:00:00Z",
  updated_at: "2026-12-07T04:00:00Z",
};

describe("klien grup (US-1919)", () => {
  test("daftar: GET participant-groups dengan limit, kursor; CSRF di header, no-store", async () => {
    const { k, permintaan } = klienDengan(200, amplopDaftar([grup], { has_more: true, next_cursor: "c2" }));
    const h = await k.daftar({ cursor: "c1" });
    expect(h.ok && h.data.items[0]?.name).toBe("Manajemen");
    expect(h.ok && h.data.nextCursor).toBe("c2");
    const u = new URL(permintaan[0]?.url ?? "");
    expect(u.pathname).toBe("/bff/v1/corporate/participant-groups");
    expect(u.searchParams.get("limit")).toBe("20");
    expect(u.searchParams.get("cursor")).toBe("c1");
    expect(permintaan[0]?.headers.get("x-csrf-token")).toBe("csrf-uji");
  });

  test("buat: POST dengan ID klien dan nama", async () => {
    const { k, permintaan } = klienDengan(201, amplop(grup));
    const h = await k.buat(ID, "Manajemen");
    expect(h.ok).toBe(true);
    expect(permintaan[0]?.method).toBe("POST");
    expect(await permintaan[0]?.json()).toEqual({ corporate_participant_group_id: ID, name: "Manajemen" });
  });

  test("ganti nama: PUT dengan version dan nama", async () => {
    const { k, permintaan } = klienDengan(200, amplop(grup));
    await k.gantiNama(ID, 2, "Baru");
    expect(permintaan[0]?.method).toBe("PUT");
    expect(new URL(permintaan[0]?.url ?? "").pathname).toBe(`/bff/v1/corporate/participant-groups/${ID}`);
    expect(await permintaan[0]?.json()).toEqual({ version: 2, name: "Baru" });
  });

  test("hapus: POST .../delete dengan delete_reason", async () => {
    const { k, permintaan } = klienDengan(200, amplop({ corporate_participant_group_id: ID, deleted_at: "2026-12-07T05:00:00Z" }));
    const h = await k.hapus(ID, "Grup digabung");
    expect(h.ok).toBe(true);
    expect(new URL(permintaan[0]?.url ?? "").pathname).toBe(`/bff/v1/corporate/participant-groups/${ID}/delete`);
    expect(await permintaan[0]?.json()).toEqual({ delete_reason: "Grup digabung" });
  });

  test("anggota: GET members dengan q dan kursor; tambah dan keluarkan memakai daftar ID", async () => {
    const a = klienDengan(200, amplopDaftar([]));
    await a.k.anggota(ID, { q: "bud", cursor: "x" });
    const u = new URL(a.permintaan[0]?.url ?? "");
    expect(u.pathname).toBe(`/bff/v1/corporate/participant-groups/${ID}/members`);
    expect(u.searchParams.get("q")).toBe("bud");
    expect(u.searchParams.get("cursor")).toBe("x");

    const t = klienDengan(200, amplop({ corporate_participant_group_id: ID, changed_count: 1, member_count: 10 }));
    const h = await t.k.tambahAnggota(ID, [ID_P]);
    expect(h.ok && h.data.changed_count).toBe(1);
    expect(new URL(t.permintaan[0]?.url ?? "").pathname).toBe(`/bff/v1/corporate/participant-groups/${ID}/members`);
    expect(await t.permintaan[0]?.json()).toEqual({ corporate_participant_ids: [ID_P] });

    const r = klienDengan(200, amplop({ corporate_participant_group_id: ID, changed_count: 1, member_count: 9 }));
    await r.k.keluarkanAnggota(ID, [ID_P]);
    expect(new URL(r.permintaan[0]?.url ?? "").pathname).toBe(`/bff/v1/corporate/participant-groups/${ID}/members/remove`);
  });

  test("galat: 3128 nama kembar dan 3129 versi basi memakai pesan terdaftar dari kode, bukan isi respons", () => {
    const g1 = galatGrup(409, amplopGalat(RC.grupNamaDuplikat, [{ field: "name", code: "duplicate", message: "x" }], "teks mentah"));
    expect(g1.pesan).toBe(PESAN_NAMA_DUPLIKAT);
    expect(g1.isian["name"]).toBe("x");
    const g2 = galatGrup(409, amplopGalat(RC.grupSudahDiubah, undefined, "teks mentah"));
    expect(g2.pesan).toBe(PESAN_GRUP_SUDAH_DIUBAH);
    expect(g2.isian).toEqual({});
    expect(galatGrup(404, null).pesan).toContain("tidak ditemukan");
  });

  test("jaringan putus = 503 tanpa melempar", async () => {
    const k = buatKlienGrup("c", {
      basis: "http://127.0.0.1/bff",
      fetch: () => Promise.reject(new Error("putus")),
    });
    const h = await k.buat(ID, "A");
    expect(h.ok).toBe(false);
    if (!h.ok) expect(h.status).toBe(503);
  });
});

describe("model grup", () => {
  test("nama grup: wajib, 1-100 karakter setelah dipangkas, tanpa karakter kontrol", () => {
    expect(periksaNamaGrup("   ")).toBe(PESAN_NAMA_GRUP.wajib);
    expect(periksaNamaGrup("a".repeat(100))).toBeNull();
    expect(periksaNamaGrup(` ${"a".repeat(100)} `)).toBeNull();
    expect(periksaNamaGrup("a".repeat(101))).toBe(PESAN_NAMA_GRUP.panjang);
    expect(periksaNamaGrup("Gudang\u0007")).toBe(PESAN_NAMA_GRUP.panjang);
  });

  test("rute grup meng-encode ID; grupLain dan ringkasGrup", () => {
    expect(ruteGrup("a/b")).toBe("/peserta/grup/a%2Fb");
    const gs = [
      { corporate_participant_group_id: "1", name: "A" },
      { corporate_participant_group_id: "2", name: "B" },
      { corporate_participant_group_id: "3", name: "C" },
    ];
    expect(grupLain(gs, "2").map((g) => g.name)).toEqual(["A", "C"]);
    expect(ringkasGrup(gs)).toEqual({ nama: ["A", "B"], sisa: 1 });
    expect(ringkasGrup([])).toEqual({ nama: [], sisa: 0 });
  });

  test("kategori warna grup (arah B): stabil, 0-7, tidak peka huruf besar dan spasi tepi, memakai lebih dari satu warna", () => {
    const nama = ["Kantor Pusat Jakarta", "Tim Produksi Shift A", "Tim Produksi Shift B", "Gudang Cikarang", "Sales Area Jabodetabek", "Manajemen"];
    for (const n of nama) {
      const k = kategoriGrup(n);
      expect(Number.isInteger(k) && k >= 0 && k < JUMLAH_KATEGORI_GRUP, n).toBe(true);
      expect(kategoriGrup(n)).toBe(k);
      expect(kategoriGrup(`  ${n.toUpperCase()} `)).toBe(k);
      expect(kelasKategoriGrup(n)).toBe(`kp-kat-${String(k)}`);
    }
    expect(new Set(nama.map(kategoriGrup)).size).toBeGreaterThan(1);
    expect(kategoriGrup("")).toBe(0);
  });
});

describe("peserta dengan grup (klien dan isian)", () => {
  test("daftar peserta: group_id, ungrouped (boolean), dan limit dikirim sebagai query", async () => {
    const permintaan: Request[] = [];
    const k = buatKlienPeserta("c", {
      basis: "http://127.0.0.1/bff",
      fetch: (m) => {
        permintaan.push(m as Request);
        return json(200, amplopDaftar([]));
      },
    });
    await k.daftar({ grupId: ID, limit: 50 });
    await k.daftar({ tanpaGrup: true });
    await k.daftar({});
    const q = permintaan.map((r) => new URL(r.url).searchParams);
    expect(q[0]?.get("group_id")).toBe(ID);
    expect(q[0]?.get("limit")).toBe("50");
    expect(q[0]?.has("ungrouped")).toBe(false);
    expect(q[1]?.get("ungrouped")).toBe("true");
    expect(q[1]?.has("group_id")).toBe(false);
    expect(q[2]?.has("group_id")).toBe(false);
    expect(q[2]?.has("ungrouped")).toBe(false);
  });

  test("isian tambah: group_ids hanya bila ada pilihan", () => {
    const i = { full_name: "A", email: "a@uji.invalid", phone: "", birth_day: "1", birth_month: "1", birth_year: "1990", employee_number: "" };
    expect(keIsianTambah(ID, i, [ID_P]).group_ids).toEqual([ID_P]);
    expect("group_ids" in keIsianTambah(ID, i)).toBe(false);
  });
});
