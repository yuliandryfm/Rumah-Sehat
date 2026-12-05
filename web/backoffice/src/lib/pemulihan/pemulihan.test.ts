// trace: ADR-032 7.3 (peran, status, pemisahan tugas, J1/J3); US-1904 AC8/AC9; rancangan A32-T15 §3.4, K-10, K-12–K-16; TD-251
import { RC } from "@rs/api-client";
import { amplop, amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { buatKlienPemulihan, galatPemulihan } from "./klien.ts";
import {
  ALASAN_TOLAK,
  BATAS_CATATAN,
  ISIAN_CATAT_KOSONG,
  KODE_SELIDIKI,
  LABEL_STATUS,
  NADA_STATUS,
  TAB_ANTREAN,
  TEKS,
  badanCatat,
  labelAlasanRiwayat,
  labelKanal,
  perluDiselidiki,
  periksaCatat,
  tabBawaan,
  type StatusPemulihan,
} from "./model.ts";

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f8057";

const konsol = { log: vi.spyOn(console, "log"), warn: vi.spyOn(console, "warn"), error: vi.spyOn(console, "error"), info: vi.spyOn(console, "info") };
beforeEach(() => {
  for (const s of Object.values(konsol)) s.mockImplementation(() => undefined);
});
afterEach(() => {
  for (const s of Object.values(konsol)) s.mockReset();
});

describe("model antrean (P8a)", () => {
  test("nama status ADR-032 7.3 dan nada badge K-12 (DG §5.6)", () => {
    const harap: Record<StatusPemulihan, [string, string]> = {
      new: ["Baru", "info"],
      awaiting_verification: ["Menunggu verifikasi", "warning"],
      verified: ["Terverifikasi", "info"],
      approved: ["Disetujui (masa tunggu)", "success"],
      executed: ["Dieksekusi", "success"],
      rejected: ["Ditolak", "danger"],
      cancelled: ["Dibatalkan", "neutral"],
      expired: ["Kedaluwarsa", "neutral"],
      closed_abuse: ["Ditutup (penyalahgunaan)", "danger"],
    };
    for (const [s, [label, nada]] of Object.entries(harap) as [StatusPemulihan, [string, string]][]) {
      expect(LABEL_STATUS[s]).toBe(label);
      expect(NADA_STATUS[s]).toBe(nada);
    }
  });

  test("tanda Perlu diselidiki hanya untuk empat kode alasan server (KEPUTUSAN-1044)", () => {
    expect([...KODE_SELIDIKI].sort()).toEqual(["owner_session", "owner_token", "peer_cancelled", "peer_rejected"]);
    for (const k of KODE_SELIDIKI) expect(perluDiselidiki({ last_reason_code: k })).toBe(true);
    for (const k of ["staff_cancelled", "abuse", "verification_failed", "precondition_failed", "", null, undefined]) {
      expect(perluDiselidiki({ last_reason_code: k })).toBe(false);
    }
  });

  test("tab antrean: urutan, saringan server, dan tab bawaan per sub-peran (K-13)", () => {
    expect(TAB_ANTREAN.map((t) => t.label)).toEqual(["Baru", "Menunggu verifikasi", "Terverifikasi", "Disetujui", "Perlu diselidiki", "Semua"]);
    expect(TAB_ANTREAN.find((t) => t.kunci === "selidiki")?.saringan).toEqual({ investigate: true });
    expect(TAB_ANTREAN.find((t) => t.kunci === "semua")?.saringan).toEqual({});
    expect(tabBawaan(["Layanan Pelanggan"])).toBe("new");
    expect(tabBawaan(["Verifikator"])).toBe("verified");
    expect(tabBawaan(["Verifikator", "Layanan Pelanggan"])).toBe("new");
    expect(tabBawaan([])).toBe("semua");
  });

  test("label kanal dan alasan riwayat; kode tidak dikenal = Alasan lain + kode", () => {
    expect(labelKanal("public_form")).toBe("Formulir publik");
    expect(labelKanal("staff_phone")).toBe("Telepon Layanan Pelanggan");
    expect(labelKanal("staff_email")).toBe("Email Layanan Pelanggan");
    expect(labelKanal("kanal_baru")).toBe("kanal_baru");
    expect(labelAlasanRiwayat("peer_rejected")).toBe("Ditolak HR rekan");
    expect(labelAlasanRiwayat("owner_token")).toBe("Dibatalkan pemilik lewat tautan email");
    expect(labelAlasanRiwayat("precondition_failed")).toBe("Dibatalkan sistem: prasyarat berubah");
    expect(labelAlasanRiwayat("identity_mismatch")).toBe("Identitas tidak cocok");
    expect(labelAlasanRiwayat("kode_baru")).toBe("Alasan lain (kode_baru)");
    expect(ALASAN_TOLAK.map((a) => [a.kode, a.label])).toEqual([
      ["verification_failed", "Verifikasi gagal"],
      ["identity_mismatch", "Identitas tidak cocok"],
      ["duplicate", "Permintaan ganda"],
      ["other", "Lainnya"],
    ]);
  });

  test("formulir catat: isian wajib, batas server, dan badan tepat lima kunci kontrak", () => {
    expect(Object.keys(periksaCatat(ISIAN_CATAT_KOSONG)).sort()).toEqual(["channel", "email", "reason_code", "requester_name"]);
    const sah = { channel: "staff_phone", email: " budi@contoh.co.id ", requester_name: " Budi ", reason_code: "lost_number", note: "  " } as const;
    expect(periksaCatat(sah)).toEqual({});
    expect(periksaCatat({ ...sah, requester_name: "a".repeat(121) }).requester_name).toBeDefined();
    expect(periksaCatat({ ...sah, note: "a".repeat(BATAS_CATATAN + 1) }).note).toBeDefined();
    expect(periksaCatat({ ...sah, note: "a".repeat(BATAS_CATATAN) })).toEqual({});
    expect(periksaCatat({ ...sah, email: "bukan-email" }).email).toBeDefined();
    expect(badanCatat(sah)).toEqual({ channel: "staff_phone", email: "budi@contoh.co.id", requester_name: "Budi", reason_code: "lost_number", note: null });
  });
});

function fetchUji(status: number, badan: unknown) {
  const panggilan: Request[] = [];
  const f = vi.fn((r: Request) => {
    panggilan.push(r);
    return Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));
  });
  return { f: f as unknown as typeof fetch, panggilan };
}

describe("klien BFF (P8a)", () => {
  test("antrean: tab memetakan ke status atau investigate=true; Semua tanpa saringan; cursor diteruskan; CSRF di header", async () => {
    const { f, panggilan } = fetchUji(200, amplopDaftar([], { has_more: false, next_cursor: null }));
    const k = buatKlienPemulihan("csrf-uji", { basis: "http://bff.test/bff", fetch: f });
    await k.antrean({ status: "new" });
    await k.antrean({ investigate: true }, "kursor-2");
    await k.antrean({});
    const url = panggilan.map((r) => new URL(r.url));
    expect(url[0]?.pathname).toBe("/bff/backoffice/v1/corporate-access-recovery-requests");
    expect(Object.fromEntries(url[0]?.searchParams ?? [])).toEqual({ limit: "20", status: "new" });
    expect(Object.fromEntries(url[1]?.searchParams ?? [])).toEqual({ limit: "20", investigate: "true", cursor: "kursor-2" });
    expect(Object.fromEntries(url[2]?.searchParams ?? [])).toEqual({ limit: "20" });
    expect(panggilan[0]?.headers.get("x-csrf-token")).toBe("csrf-uji");
  });

  test("detail memakai path permintaan; catat mengirim badan apa adanya", async () => {
    const { f, panggilan } = fetchUji(202, amplop({ status: "accepted" }));
    const k = buatKlienPemulihan("c", { basis: "http://bff.test/bff", fetch: f });
    await k.detail(ID);
    const badan = { channel: "staff_email", email: "b@contoh.co.id", requester_name: "B", reason_code: "other", note: null } as const;
    expect((await k.catat(badan)).ok).toBe(true);
    expect(new URL(panggilan[0]?.url ?? "").pathname).toBe(`/bff/backoffice/v1/corporate-access-recovery-requests/${ID}`);
    expect(panggilan[1]?.method).toBe("POST");
    expect(await panggilan[1]?.json()).toEqual(badan);
  });

  test("pesan galat dipilih dari kode, bukan isi respons mentah (§3.4)", () => {
    expect(galatPemulihan(403, amplopGalat(RC.tidakDiizinkan, undefined, "Akses ditolak")).pesan).toBe("Akun Anda tidak memiliki akses ke tindakan ini.");
    expect(galatPemulihan(404, amplopGalat(RC.tidakDitemukan, undefined, "Data tidak ditemukan")).pesan).toBe("Data tidak ditemukan.");
    expect(galatPemulihan(409, amplopGalat(RC.konflikStatus, undefined, "Konflik status")).pesan).toBe("Status permintaan sudah berubah. Muat ulang detail.");
    expect(galatPemulihan(403, amplopGalat(RC.csrfDitolak, undefined, "Permintaan tidak dapat diverifikasi")).pesan).toBe(
      "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
    );
    expect(galatPemulihan(500, { metadata: { rc: "9999", message: "<b>bocor</b>" } }).pesan).not.toContain("bocor"); // rc-uji-negatif
  });

  test("formulir catat: 404 = belum dinyalakan, 3117 = email sendiri, 429 = batas akun, 422 = per isian", () => {
    expect(galatPemulihan(404, {}, "catat").pesan).toBe(TEKS.fiturMati);
    expect(galatPemulihan(409, amplopGalat(RC.pemulihanPemisahanTugas, undefined, "Permintaan ini tidak dapat Anda proses (pemisahan tugas)"), "catat").pesan).toBe(
      "Email akun HR sama dengan email akun Anda.",
    );
    expect(galatPemulihan(429, amplopGalat(RC.terlaluBanyakPermintaan, undefined, "Terlalu banyak permintaan"), "catat").pesan).toBe("Terlalu banyak permintaan dari akun Anda.");
    const g = galatPemulihan(422, amplopGalat(RC.dataTidakValid, [{ field: "email", code: "invalid", message: "Email harus berupa alamat email yang sah" }], "Data tidak valid"), "catat");
    expect(g.isian).toEqual({ email: "Email harus berupa alamat email yang sah" });
  });

  test("galat jaringan = 503 tanpa mencatat apa pun ke console", async () => {
    const k = buatKlienPemulihan("c", { basis: "http://bff.test/bff", fetch: (() => Promise.reject(new Error("putus budi@contoh.co.id"))) as unknown as typeof fetch });
    const h = await k.catat({ channel: "staff_phone", email: "budi@contoh.co.id", requester_name: "Budi", reason_code: "other", note: null });
    expect(h.ok).toBe(false);
    if (!h.ok) expect(h.status).toBe(503);
    for (const s of Object.values(konsol)) expect(s).not.toHaveBeenCalled();
  });
});
