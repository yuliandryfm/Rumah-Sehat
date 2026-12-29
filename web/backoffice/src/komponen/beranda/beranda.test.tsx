import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { buatKlienRingkasanBeranda } from "../../lib/beranda/klien.ts";
import { formatLama, inisialEmail, invoiceDariApi, keputusanDariApi, keputusanUntukAplikasi, labelHariPendek, labelJumlah, menitSejak, nilaiJumlah, persenUmur, salam } from "../../lib/beranda/ringkas.ts";
import { jumlahTab } from "../NavTab.tsx";
import { muatData, PenyediaAntrean, useAntrean, type DataAntrean, type KlienBeranda } from "../PenyediaAntrean.tsx";
import { menungguAplikasi, PilihAplikasi } from "../aplikasi/PilihAplikasi.tsx";
import { Beranda, KartuKeputusan, saringData } from "./Beranda.tsx";

// trace: CR-055 (Beranda staf; opsi B KEPUTUSAN-1577/1584: work-queue-summary, me/decision-summary, overdue-invoice-summary)

vi.mock("next/navigation", () => ({ usePathname: () => "/" }));

afterEach(() => {
  cleanup();
});

const SEKARANG = Date.parse("2027-03-01T07:20:00Z"); // 14.20 WIB
const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = () => Promise.resolve({ ok: false as const });

const identitas = (n: number) =>
  Array.from({ length: n }, (_, i) => ({
    identity_verification_request_id: `iv-${String(i)}`,
    full_name: `Pasien Sintetis ${String(i)}`,
    document_type: i % 2 === 0 ? "ktp" : "kk",
    submitted_at: new Date(SEKARANG - (i + 1) * 60 * 60_000).toISOString(),
  })) as never[];

const persetujuan = [
  { id: "fa-1", bank_reference: "MLN-UJI-001", amount_idr: 2_590_000, status: "pending_approval", requested_by_me: true },
  { id: "fa-2", bank_reference: "MLN-UJI-002", amount_idr: 1_000_000, status: "reversal_pending", requested_by_me: false },
] as never[];

const RINGKASAN_KOSONG = { as_of: "2027-03-01T07:20:00Z", queues: [] };
const KEPUTUSAN_API = {
  total: 21,
  dates: ["2027-02-23", "2027-02-24", "2027-02-25", "2027-02-26", "2027-02-27", "2027-02-28", "2027-03-01"],
  daily_totals: [0, 3, 5, 2, 0, 0, 11],
  series: [
    { decision_type: "identity_verification", daily_counts: [0, 3, 5, 2, 0, 0, 5], total: 15 },
    { decision_type: "corporate_verification", daily_counts: [0, 0, 0, 0, 0, 0, 6], total: 6 },
  ],
};
const INVOICE_API = {
  as_of_date: "2027-03-01",
  overdue_count: 7,
  overdue_total_idr: 8_540_000,
  items: [
    { b2b_invoice_id: "inv-1", invoice_number: "IV-UJI-0001", company_legal_name: "PT Contoh Sintetis", days_overdue: 12, due_date: "2027-02-17", total_idr: 1_221_000 },
    { b2b_invoice_id: "inv-2", invoice_number: "IV-UJI-0002", company_legal_name: "CV Uji Nusantara", days_overdue: 3, due_date: "2027-02-26", total_idr: 2_000_000 },
  ],
};

function klien(o: Partial<KlienBeranda> = {}): KlienBeranda & { panggil: string[] } {
  const panggil: string[] = [];
  const catat =
    <A extends unknown[], R>(nama: string, f: (...a: A) => R) =>
    (...a: A): R => {
      panggil.push(nama);
      return f(...a);
    };
  return {
    panggil,
    identitas: catat("identitas", o.identitas ?? (() => ok({ items: identitas(3), hasMore: false }))),
    perusahaan: catat("perusahaan", o.perusahaan ?? (() => ok({ items: [], hasMore: false }))),
    pemulihan: catat("pemulihan", o.pemulihan ?? (() => ok({ items: [], hasMore: false }))),
    persetujuan: catat("persetujuan", o.persetujuan ?? (() => ok(persetujuan))),
    ringkasanMutasi: catat("ringkasanMutasi", o.ringkasanMutasi ?? (() => ok({ pending_count: 3, follow_up_count: 1, unallocated_idr: 500_000 }))),
    ringkasanAntrean: catat("ringkasanAntrean", o.ringkasanAntrean ?? (() => ok(RINGKASAN_KOSONG as never))),
    keputusan: catat("keputusan", o.keputusan ?? (() => ok(KEPUTUSAN_API as never))),
    invoiceTerlambat: catat("invoiceTerlambat", o.invoiceTerlambat ?? (() => ok(INVOICE_API as never))),
  };
}

describe("ringkas: angka dan waktu Beranda", () => {
  test("labelJumlah: total pasti bila ada; tanpa total, has_more memberi batas bawah '20+'", () => {
    expect(labelJumlah({ items: identitas(3), hasMore: false })).toBe("3");
    expect(labelJumlah({ items: identitas(20), hasMore: true })).toBe("20+");
    expect(labelJumlah({ items: identitas(20), hasMore: true, total: 47 })).toBe("47");
    expect(labelJumlah({ items: [], hasMore: false, total: 0 })).toBe("0");
    expect(nilaiJumlah({ items: identitas(20), total: 47 })).toBe(47);
    expect(nilaiJumlah({ items: identitas(20) })).toBe(20);
  });

  test("menitSejak, formatLama, persenUmur (negatif dan tidak sah = 0)", () => {
    expect(menitSejak(new Date(SEKARANG - 379 * 60_000).toISOString(), SEKARANG)).toBe(379);
    expect(menitSejak("bukan-tanggal", SEKARANG)).toBe(0);
    expect(menitSejak(new Date(SEKARANG + 60_000).toISOString(), SEKARANG)).toBe(0);
    expect(formatLama(379)).toBe("6 j 19 m");
    expect(formatLama(5)).toBe("0 j 05 m");
    expect(formatLama(1440 + 180)).toBe("1 hari 3 j");
    expect(persenUmur(50, 100)).toBe(50);
    expect(persenUmur(0, 100)).toBe(4);
    expect(persenUmur(10, 0)).toBe(100);
  });

  test("salam menurut jam WIB; inisial dari email", () => {
    expect(salam(new Date("2027-03-01T01:00:00Z"))).toBe("Selamat pagi"); // 08.00 WIB
    expect(salam(new Date("2027-03-01T05:00:00Z"))).toBe("Selamat siang"); // 12.00 WIB
    expect(salam(new Date("2027-03-01T09:00:00Z"))).toBe("Selamat sore"); // 16.00 WIB
    expect(salam(new Date("2027-03-01T14:00:00Z"))).toBe("Selamat malam"); // 21.00 WIB
    expect(inisialEmail("rina.verifikator@contoh.id")).toBe("RV");
    expect(inisialEmail("ab@contoh.id")).toBe("AB");
    expect(inisialEmail("@contoh.id")).toBe("?");
  });
});

describe("jumlahTab", () => {
  test("hanya antrean yang angkanya tersedia; kosong, gagal, atau menu lain tanpa angka", () => {
    const d: DataAntrean = {
      identitas: { items: identitas(20), hasMore: true },
      perusahaan: { items: [], hasMore: false },
      pemulihan: null,
      persetujuan,
      dimuatPada: SEKARANG,
    };
    expect(jumlahTab("/verifikasi", d)).toBe("20+");
    expect(jumlahTab("/verifikasi-perusahaan", d)).toBeNull();
    expect(jumlahTab("/pemulihan-akses", d)).toBeNull();
    expect(jumlahTab("/persetujuan-keuangan", d)).toBe("2");
    expect(jumlahTab("/mutasi-bank", d)).toBeNull();
    expect(jumlahTab("/verifikasi", { dimuatPada: null })).toBeNull();
    expect(jumlahTab("/verifikasi", { identitas: { items: identitas(20), hasMore: true, total: 31 }, dimuatPada: 1 })).toBe("31");
    expect(jumlahTab("/persetujuan-keuangan", { persetujuan, persetujuanRingkas: { total: 12, tertua: null }, dimuatPada: 1 })).toBe("12");
    expect(jumlahTab("/persetujuan-keuangan", { persetujuan: null, persetujuanRingkas: { total: 3, tertua: null }, dimuatPada: 1 })).toBe("3");
    expect(jumlahTab("/persetujuan-keuangan", { persetujuanRingkas: { total: 0, tertua: null }, dimuatPada: 1 })).toBeNull();
  });
});

describe("muatData: endpoint sesuai sub-peran (gagal-tertutup)", () => {
  test("Verifikator: identitas, perusahaan, pemulihan tab Terverifikasi, ringkasan antrean dan keputusan; tanpa keuangan dan invoice", async () => {
    const k = klien();
    const d = await muatData(k, ["Verifikator"], () => SEKARANG);
    expect([...k.panggil].sort()).toEqual(["identitas", "keputusan", "pemulihan", "perusahaan", "ringkasanAntrean"]);
    expect(d.pemulihanTab).toBe("Terverifikasi");
    expect(d.mutasi).toBeUndefined();
    expect(d.persetujuan).toBeUndefined();
    expect(d.invoiceLewat).toBeUndefined();
    expect(d.keputusan?.total).toBe(21);
    expect(d.dimuatPada).toBe(SEKARANG);
  });

  test("Keuangan: persetujuan, mutasi, ringkasan antrean, keputusan, invoice; Super Admin tanpa mutasi; Layanan Pelanggan tab Baru tanpa keputusan", async () => {
    const k = klien();
    await muatData(k, ["Keuangan"]);
    expect([...k.panggil].sort()).toEqual(["invoiceTerlambat", "keputusan", "persetujuan", "ringkasanAntrean", "ringkasanMutasi"]);
    const k2 = klien();
    await muatData(k2, ["Super Admin"]);
    expect([...k2.panggil].sort()).toEqual(["invoiceTerlambat", "keputusan", "persetujuan", "ringkasanAntrean"]);
    const k3 = klien();
    expect((await muatData(k3, ["Layanan Pelanggan"])).pemulihanTab).toBe("Baru");
    expect([...k3.panggil].sort()).toEqual(["pemulihan", "ringkasanAntrean"]);
  });

  test("jumlah persis dan tertua dari ringkasan menggantikan 'N+'; tab pemulihan mengikuti isi tab tujuan (Baru = daftar tab, Terverifikasi = approval)", async () => {
    const ringkasan = {
      as_of: "2027-03-01T07:20:00Z",
      queues: [
        { queue: "identity_verification", waiting_count: 47, oldest_waiting_since: "2027-02-27T07:20:00Z" },
        { queue: "corporate_verification", waiting_count: 0, oldest_waiting_since: null },
        { queue: "corporate_access_recovery_intake", waiting_count: 4, oldest_waiting_since: "2027-03-01T05:20:00Z" },
        { queue: "corporate_access_recovery_approval", waiting_count: 9, oldest_waiting_since: "2027-03-01T06:20:00Z" },
        { queue: "finance_approval", waiting_count: 12, oldest_waiting_since: "2027-02-28T07:20:00Z" },
      ],
    };
    const dasar = { ringkasanAntrean: () => ok(ringkasan as never), identitas: () => ok({ items: identitas(20), hasMore: true }) };
    const v = await muatData(klien(dasar), ["Verifikator"]);
    expect(labelJumlah(v.identitas ?? { items: [], hasMore: false })).toBe("47");
    expect(v.identitas?.tertua).toBe("2027-02-27T07:20:00Z");
    expect(v.perusahaan?.total).toBe(0);
    expect(v.pemulihan?.total).toBe(9);
    // TD-596: tab "Baru" hanya memuat `new`; intake (new + awaiting_verification) tidak dipakai sebagai angka tab.
    const lp = await muatData(klien(dasar), ["Layanan Pelanggan"]);
    expect(lp.pemulihan?.total).toBeUndefined();
    expect(lp.pemulihanDiambil).toBe(4);
    const kp = await muatData(klien(dasar), ["Keuangan"]);
    expect(kp.persetujuanRingkas).toEqual({ total: 12, tertua: "2027-02-28T07:20:00Z" });
  });

  test("TD-596: Layanan Pelanggan tab Baru = isi daftar tab Baru; selisih intake ditampilkan sebagai 'sudah diambil' hanya bila daftar lengkap", async () => {
    const pemulihan = (n: number) => Array.from({ length: n }, (_, i) => ({ request_id: `r-${String(i)}`, corporate_legal_name: `PT Sintetis ${String(i)}`, created_at: "2027-03-01T05:20:00Z" })) as never[];
    const ringkasan = (intake: number) => ({
      as_of: "2027-03-01T07:20:00Z",
      queues: [{ queue: "corporate_access_recovery_intake", waiting_count: intake, oldest_waiting_since: "2027-03-01T04:20:00Z" }],
    });
    const d = await muatData(klien({ ringkasanAntrean: () => ok(ringkasan(5) as never), pemulihan: () => ok({ items: pemulihan(2), hasMore: false }) }), ["Layanan Pelanggan"]);
    expect(labelJumlah(d.pemulihan ?? { items: [], hasMore: false })).toBe("2");
    expect(d.pemulihan?.tertua).toBeUndefined(); // terlama dihitung dari butir tab Baru, bukan dari intake
    expect(d.pemulihanDiambil).toBe(3);
    // Negatif: daftar tab Baru belum lengkap (has_more) = angka "20+" dan tanpa selisih (tidak menghitung dari sebagian data).
    const penuh = await muatData(klien({ ringkasanAntrean: () => ok(ringkasan(31) as never), pemulihan: () => ok({ items: pemulihan(20), hasMore: true }) }), ["Layanan Pelanggan"]);
    expect(labelJumlah(penuh.pemulihan ?? { items: [], hasMore: false })).toBe("20+");
    expect(penuh.pemulihanDiambil).toBeUndefined();
    // Negatif: ringkasan gagal = tanpa selisih; snapshot tidak serentak (daftar > intake) dijepit ke 0, bukan negatif.
    expect((await muatData(klien({ ringkasanAntrean: gagal, pemulihan: () => ok({ items: pemulihan(2), hasMore: false }) }), ["Layanan Pelanggan"])).pemulihanDiambil).toBeUndefined();
    expect((await muatData(klien({ ringkasanAntrean: () => ok(ringkasan(1) as never), pemulihan: () => ok({ items: pemulihan(2), hasMore: false }) }), ["Layanan Pelanggan"])).pemulihanDiambil).toBe(0);
    // Negatif: Verifikator (tab Terverifikasi) tidak mendapat selisih tahap Layanan Pelanggan.
    expect((await muatData(klien({ ringkasanAntrean: () => ok(ringkasan(5) as never) }), ["Verifikator"])).pemulihanDiambil).toBeUndefined();
  });

  test("bo33: antrean corporate_access_recovery_new = jumlah persis dan tertua tab Baru; selisih intake persis walau daftar has_more", async () => {
    const pemulihan = (n: number) => Array.from({ length: n }, (_, i) => ({ request_id: `r-${String(i)}`, corporate_legal_name: `PT Sintetis ${String(i)}`, created_at: "2027-03-01T05:20:00Z" })) as never[];
    const ringkasan = {
      as_of: "2027-03-01T07:05:00Z",
      queues: [
        { queue: "corporate_access_recovery_intake", waiting_count: 31, oldest_waiting_since: "2027-02-27T04:20:00Z" },
        { queue: "corporate_access_recovery_new", waiting_count: 26, oldest_waiting_since: "2027-02-28T04:20:00Z" },
        { queue: "corporate_access_recovery_approval", waiting_count: 9, oldest_waiting_since: "2027-03-01T06:20:00Z" },
      ],
    };
    const dasar = { ringkasanAntrean: () => ok(ringkasan as never), pemulihan: () => ok({ items: pemulihan(20), hasMore: true }) };
    const lp = await muatData(klien(dasar), ["Layanan Pelanggan"], () => SEKARANG);
    expect(labelJumlah(lp.pemulihan ?? { items: [], hasMore: false })).toBe("26");
    expect(lp.pemulihan?.tertua).toBe("2027-02-28T04:20:00Z"); // tertua `new`, bukan tertua intake
    expect(lp.pemulihanDiambil).toBe(5);
    expect(lp.asOfServer).toBe(Date.parse("2027-03-01T07:05:00Z"));
    // Negatif: Verifikator (tab Terverifikasi) tetap memakai antrean approval, tidak memakai `new` dan tanpa selisih.
    const v = await muatData(klien(dasar), ["Verifikator"]);
    expect(v.pemulihan?.total).toBe(9);
    expect(v.pemulihanDiambil).toBeUndefined();
    // Negatif: snapshot tidak serentak (new > intake) dijepit ke 0, bukan negatif.
    const miring = { as_of: ringkasan.as_of, queues: [{ ...ringkasan.queues[0], waiting_count: 3 }, ringkasan.queues[1]] };
    expect((await muatData(klien({ ...dasar, ringkasanAntrean: () => ok(miring as never) }), ["Layanan Pelanggan"])).pemulihanDiambil).toBe(0);
    // Negatif: ringkasan gagal atau as_of tidak sah = tanpa as_of server (kartu kembali ke jam peramban), tanpa angka karangan.
    const gagalR = await muatData(klien({ ...dasar, ringkasanAntrean: gagal }), ["Layanan Pelanggan"]);
    expect(gagalR.asOfServer).toBeUndefined();
    expect(labelJumlah(gagalR.pemulihan ?? { items: [], hasMore: false })).toBe("20+");
    expect((await muatData(klien({ ...dasar, ringkasanAntrean: () => ok({ ...ringkasan, as_of: "bukan-waktu" } as never) }), ["Layanan Pelanggan"])).asOfServer).toBeUndefined();
  });

  test("TD-596: waktu 'Data diperbarui' dari as_of server; tanpa ringkasan, ringkasan gagal, atau as_of tidak sah = jam peramban", async () => {
    const d = await muatData(klien({ ringkasanAntrean: () => ok({ as_of: "2027-03-01T07:05:00Z", queues: [] } as never) }), ["Verifikator"], () => SEKARANG);
    expect(d.waktuData).toBe(Date.parse("2027-03-01T07:05:00Z"));
    expect(d.dimuatPada).toBe(SEKARANG); // kesegaran 30 detik tetap memakai jam peramban
    expect((await muatData(klien({ ringkasanAntrean: gagal }), ["Verifikator"], () => SEKARANG)).waktuData).toBe(SEKARANG);
    expect((await muatData(klien({ ringkasanAntrean: () => ok({ as_of: "bukan-waktu", queues: [] } as never) }), ["Verifikator"], () => SEKARANG)).waktuData).toBe(SEKARANG);
    expect((await muatData(klien(), ["Konten"], () => SEKARANG)).waktuData).toBe(SEKARANG);
  });

  test("negatif: galat per antrean atau per kartu menjadi null; ringkasan gagal = kembali ke batas bawah, tidak ada angka karangan", async () => {
    const d = await muatData(klien({ identitas: gagal, ringkasanMutasi: gagal, keputusan: gagal, invoiceTerlambat: gagal, ringkasanAntrean: gagal }), ["Verifikator", "Keuangan"]);
    expect(d.identitas).toBeNull();
    expect(d.mutasi).toBeNull();
    expect(d.keputusan).toBeNull();
    expect(d.invoiceLewat).toBeNull();
    expect(d.perusahaan).toEqual({ items: [], hasMore: false });
    expect(d.persetujuanRingkas).toBeUndefined();
  });

  test("negatif: pemanggilan yang melempar galat tidak menjatuhkan hasil lain", async () => {
    const lempar = () => Promise.reject(new Error("jaringan putus"));
    const d = await muatData(klien({ ringkasanAntrean: lempar, invoiceTerlambat: lempar }), ["Keuangan"]);
    expect(d.invoiceLewat).toBeNull();
    expect(d.mutasi?.pending_count).toBe(3);
    expect(d.persetujuan).toHaveLength(2);
  });

  test("negatif: sub-peran fiktif, tak dikenal, atau profil gagal (kosong) tidak memanggil apa pun", async () => {
    const k = klien();
    await muatData(k, ["Konten"]);
    await muatData(k, ["Auditor", "Petugas PDP"]);
    await muatData(k, ["Admin Fiktif"]);
    await muatData(k, []);
    expect(k.panggil).toEqual([]);
  });
});

describe("CR-063: muatData dan Beranda per aplikasi Back Office", () => {
  test("negatif: endpoint aplikasi yang tidak dipegang tidak dipanggil (Verifikator tanpa Aplikasi Pasien, Keuangan tanpa Umum)", async () => {
    const k = klien();
    await muatData(k, ["Verifikator"], () => SEKARANG, ["corporate_web"]);
    expect(k.panggil).not.toContain("identitas");
    expect(k.panggil).toEqual(expect.arrayContaining(["perusahaan", "pemulihan", "ringkasanAntrean", "keputusan"]));
    const k2 = klien();
    await muatData(k2, ["Keuangan"], () => SEKARANG, ["corporate_web"]);
    expect(k2.panggil).not.toContain("persetujuan");
    expect(k2.panggil).not.toContain("ringkasanMutasi");
    expect(k2.panggil).toContain("invoiceTerlambat");
    const k3 = klien();
    await muatData(k3, ["Keuangan"], () => SEKARANG, ["general"]);
    expect(k3.panggil).not.toContain("invoiceTerlambat");
    expect(k3.panggil).toEqual(expect.arrayContaining(["persetujuan", "ringkasanMutasi"]));
  });

  test("saringData: hanya kartu milik aplikasi; tanpa aplikasi = semua; Keputusan Anda tidak di aplikasi tanpa jenis keputusan", () => {
    const d: DataAntrean = { identitas: null, perusahaan: null, pemulihan: null, persetujuan: null, mutasi: null, invoiceLewat: null, keputusan: null, dimuatPada: 1 };
    expect(Object.keys(saringData(d, "patient_app")).sort()).toEqual(["dimuatPada", "identitas", "keputusan"]);
    expect(Object.keys(saringData(d, "corporate_web")).sort()).toEqual(["dimuatPada", "invoiceLewat", "keputusan", "pemulihan", "perusahaan"]);
    expect(Object.keys(saringData(d, "general")).sort()).toEqual(["dimuatPada", "keputusan", "mutasi", "persetujuan"]);
    expect(Object.keys(saringData(d, "public_site"))).toEqual(["dimuatPada"]);
    expect(saringData(d, undefined)).toBe(d);
  });

  test("Keputusan Anda per aplikasi: total, garis harian, dan rincian hanya dari jenis milik aplikasi; jenis tak dikenal dibuang", () => {
    const semua = keputusanDariApi({
      ...KEPUTUSAN_API,
      series: [...KEPUTUSAN_API.series, { decision_type: "jenis_baru", daily_counts: [0, 0, 0, 0, 0, 0, 4], total: 4 }],
    } as never);
    const pasien = keputusanUntukAplikasi(semua, "patient_app");
    expect(pasien.total).toBe(15);
    expect(pasien.perHari.map((h) => h.jumlah)).toEqual([0, 3, 5, 2, 0, 0, 5]);
    expect(pasien.rincian).toEqual([{ label: "Verifikasi identitas", jumlah: 15 }]);
    const korporat = keputusanUntukAplikasi(semua, "corporate_web");
    expect(korporat.total).toBe(6);
    expect(korporat.rincian).toEqual([{ label: "Verifikasi perusahaan", jumlah: 6 }]);
    const umum = keputusanUntukAplikasi(semua, "general");
    expect(umum.total).toBe(0);
    expect(umum.rincian).toEqual([]);
    expect(umum.perHari.every((h) => h.jumlah === 0)).toBe(true);
    const d: DataAntrean = { keputusan: semua, dimuatPada: 1 };
    expect(saringData(d, "corporate_web").keputusan?.total).toBe(6);
  });

  test("Beranda aplikasi Pasien: nama aplikasi di jejak, kartu identitas saja", async () => {
    render(
      <PenyediaAntrean csrfToken="t" subPeran={["Verifikator"]} aplikasi={["patient_app", "corporate_web"]} klien={klien()}>
        <Beranda sekarang={() => SEKARANG} aplikasi="patient_app" />
      </PenyediaAntrean>,
    );
    expect(await screen.findByRole("link", { name: "Buka antrean Verifikasi identitas" })).toBeTruthy();
    expect(screen.queryByRole("link", { name: "Buka antrean Verifikasi perusahaan" })).toBeNull();
    expect(screen.getByText("Aplikasi Pasien")).toBeTruthy();
  });

  test("Pilih aplikasi: kartu hanya untuk aplikasi yang dipegang, jumlah menu sub-peran, angka menunggu; tanpa menu = tidak dapat dibuka", async () => {
    render(
      <PenyediaAntrean csrfToken="t" subPeran={["Verifikator"]} aplikasi={["patient_app", "public_site"]} klien={klien()}>
        <PilihAplikasi aplikasi={["patient_app", "public_site"]} subPeran={["Verifikator"]} />
      </PenyediaAntrean>,
    );
    const daftar = screen.getByRole("list", { name: "Aplikasi Anda" });
    expect(within(daftar).getAllByRole("listitem")).toHaveLength(2);
    const pasien = within(daftar).getByRole("link", { name: /Aplikasi Pasien/ });
    expect(pasien.getAttribute("href")).toBe("/aplikasi/pasien");
    expect(pasien.textContent).toContain("1 menu");
    await waitFor(() => {
      expect(pasien.textContent).toMatch(/\d+ menunggu/);
    });
    expect(within(daftar).queryByRole("link", { name: /Situs Ruang Sehat/ })).toBeNull();
    expect(within(daftar).getByText("Belum ada menu untuk sub-peran Anda")).toBeTruthy();
    expect(screen.queryByText("Web Korporat")).toBeNull();
  });

  test("Pilih aplikasi tanpa aplikasi: pernyataan kosong; menungguAplikasi tanpa antrean = null", () => {
    render(<PilihAplikasi aplikasi={[]} subPeran={["Verifikator"]} />);
    expect(screen.getByRole("heading", { name: "Belum ada aplikasi" })).toBeTruthy();
    expect(menungguAplikasi("practitioner_app", { dimuatPada: 1 })).toBeNull();
    expect(menungguAplikasi("corporate_web", { perusahaan: { items: [], hasMore: false, total: 2 }, pemulihan: { items: [], hasMore: false, total: 3 }, dimuatPada: 1 })).toBe(5);
  });
});

function pasang(sub: readonly string[], k: KlienBeranda) {
  return render(
    <PenyediaAntrean csrfToken="t" subPeran={sub} email="rina.verifikator@contoh.id" klien={k}>
      <Beranda sekarang={() => SEKARANG} />
    </PenyediaAntrean>,
  );
}

describe("Beranda staf", () => {
  test("Verifikator: salam, kartu antrean dengan angka, terlama, KTP/KK, tiga butir terlama, tautan antrean", async () => {
    pasang(["Verifikator"], klien());
    const kartu = await screen.findByRole("region", { name: "Verifikasi identitas" });
    await waitFor(() => {
      expect(within(kartu).getByText("3")).toBeDefined();
    });
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Selamat siang");
    expect(kartu.textContent).toContain("Terlama 3 j 00 m");
    expect(kartu.textContent).toContain("KTP 2 · KK 1");
    expect(within(kartu).getAllByRole("listitem")).toHaveLength(3);
    expect(within(kartu).getByRole("link", { name: "Buka antrean Verifikasi identitas" }).getAttribute("href")).toBe("/verifikasi");
    expect(screen.getByRole("region", { name: "Pemulihan akses HR" }).textContent).toContain("tab Terverifikasi");
    expect(screen.getByRole("list", { name: "Sub-peran Anda" }).textContent).toBe("Verifikator");
    expect(screen.getByText("rina.verifikator@contoh.id")).toBeDefined();
    expect(screen.queryByRole("region", { name: "Keuangan" })).toBeNull();
  });

  test("halaman penuh dengan has_more: '20+' dan rincian KTP/KK disembunyikan (tidak menghitung dari sebagian data)", async () => {
    pasang(["Verifikator"], klien({ identitas: () => ok({ items: identitas(20), hasMore: true }) }));
    const kartu = await screen.findByRole("region", { name: "Verifikasi identitas" });
    await waitFor(() => {
      expect(kartu.querySelector(".bo-q__besar")?.textContent).toBe("20+menunggu");
    });
    expect(kartu.textContent).not.toMatch(/KTP \d/);
    expect(document.querySelector(".bo-sebaran__atas")?.textContent).toBe("20+pekerjaan menunggu di 3 antrean Anda");
  });

  test("TD-596 (cadangan API tanpa antrean new): kartu Pemulihan akses HR Layanan Pelanggan = isi tab Baru, permintaan yang sudah diambil disebut terpisah; jam dari as_of server", async () => {
    const butir = [
      { request_id: "r-1", corporate_legal_name: "PT Sintetis Satu", created_at: "2027-03-01T05:20:00Z" },
      { request_id: "r-2", corporate_legal_name: "PT Sintetis Dua", created_at: "2027-03-01T06:20:00Z" },
    ] as never[];
    const ringkasan = { as_of: "2027-03-01T06:05:00Z", queues: [{ queue: "corporate_access_recovery_intake", waiting_count: 5, oldest_waiting_since: "2027-02-28T07:20:00Z" }] };
    pasang(["Layanan Pelanggan"], klien({ ringkasanAntrean: () => ok(ringkasan as never), pemulihan: () => ok({ items: butir, hasMore: false }) }));
    const kartu = await screen.findByRole("region", { name: "Pemulihan akses HR" });
    await waitFor(() => {
      expect(kartu.querySelector(".bo-q__besar")?.textContent).toBe("2permintaan");
    });
    // Terlama dari butir tab Baru, bukan dari intake (1 hari) yang memuat permintaan berstatus lain; dasar lama tunggu =
    // as_of server 06.05 UTC (bo33), jadi butir 05.20 UTC = 45 menit (jam peramban 07.20 UTC akan memberi 2 j).
    expect(kartu.querySelector(".bo-q__lama")?.textContent).toBe("Terlama 0 j 45 m · tab Baru · 3 lagi di tab Menunggu verifikasi");
    expect(document.querySelector(".bo-sebaran__atas")?.textContent).toBe("2pekerjaan menunggu di antrean Anda");
    // Jam server 06.05 UTC = 13.05 WIB, bukan jam peramban.
    expect(screen.getByText("13.05 WIB")).toBeDefined();
  });

  test("bo33: kartu Pemulihan akses HR memakai antrean corporate_access_recovery_new: jumlah persis (bukan '20+') dan Terlama terhadap as_of server", async () => {
    const butir = Array.from({ length: 20 }, (_, i) => ({ request_id: `r-${String(i)}`, corporate_legal_name: `PT Sintetis ${String(i)}`, created_at: "2027-03-01T03:05:00Z" })) as never[];
    const ringkasan = {
      as_of: "2027-03-01T06:05:00Z",
      queues: [
        { queue: "corporate_access_recovery_intake", waiting_count: 31, oldest_waiting_since: "2027-02-27T06:05:00Z" },
        { queue: "corporate_access_recovery_new", waiting_count: 26, oldest_waiting_since: "2027-03-01T03:05:00Z" },
        { queue: "corporate_access_recovery_approval", waiting_count: 2, oldest_waiting_since: "2027-03-01T05:05:00Z" },
      ],
    };
    pasang(["Layanan Pelanggan"], klien({ ringkasanAntrean: () => ok(ringkasan as never), pemulihan: () => ok({ items: butir, hasMore: true }) }));
    const kartu = await screen.findByRole("region", { name: "Pemulihan akses HR" });
    await waitFor(() => {
      expect(kartu.querySelector(".bo-q__besar")?.textContent).toBe("26permintaan");
    });
    // 06.05 - 03.05 UTC = 3 j terhadap as_of; jam peramban (07.20 UTC) akan memberi 4 j 15 m. Selisih 31 - 26 = 5.
    expect(kartu.querySelector(".bo-q__lama")?.textContent).toBe("Terlama 3 j 00 m · tab Baru · 5 lagi di tab Menunggu verifikasi");
    expect(within(kartu).getAllByRole("listitem")[0]?.textContent).toContain("3 j 00 m");
    expect(document.querySelector(".bo-sebaran__atas")?.textContent).toBe("26pekerjaan menunggu di antrean Anda");
  });

  test("Keuangan: kartu Persetujuan (diajukan oleh Anda, pembalik) dan Keuangan dari ringkasan mutasi", async () => {
    pasang(["Keuangan"], klien());
    const p = await screen.findByRole("region", { name: "Persetujuan Keuangan" });
    await waitFor(() => {
      expect(p.textContent).toContain("1 diajukan oleh Anda");
    });
    expect(p.textContent).toContain("MLN-UJI-002Pembalik");
    const f = screen.getByRole("region", { name: "Keuangan" });
    expect(f.textContent).toContain("Mutasi menunggu keputusan3");
    expect(f.textContent).toContain("Perlu tindak lanjut1");
  });

  test("jumlah persis dan tertua dari ringkasan: tanpa '+', terlama dari seluruh antrean; antrean perusahaan berlabel 'siap diverifikasi'", async () => {
    const ringkasan = {
      as_of: "2027-03-01T07:20:00Z",
      queues: [
        { queue: "identity_verification", waiting_count: 47, oldest_waiting_since: "2027-02-28T07:20:00Z" },
        { queue: "corporate_verification", waiting_count: 3, oldest_waiting_since: "2027-03-01T05:20:00Z" },
        { queue: "corporate_access_recovery_approval", waiting_count: 0, oldest_waiting_since: null },
      ],
    };
    pasang(["Verifikator"], klien({ ringkasanAntrean: () => ok(ringkasan as never), identitas: () => ok({ items: identitas(20), hasMore: true }) }));
    const kartu = await screen.findByRole("region", { name: "Verifikasi identitas" });
    await waitFor(() => {
      expect(kartu.querySelector(".bo-q__besar")?.textContent).toBe("47menunggu");
    });
    expect(kartu.textContent).toContain("Terlama 1 hari 0 j");
    expect(kartu.textContent).not.toMatch(/KTP \d/); // total 47 > 20 dimuat: rincian KTP/KK tidak dihitung dari sebagian data
    expect(screen.getByRole("region", { name: "Verifikasi perusahaan" }).querySelector(".bo-q__besar")?.textContent).toBe("3siap diverifikasi");
    expect(document.querySelector(".bo-sebaran__atas")?.textContent).toBe("50pekerjaan menunggu di 3 antrean Anda");
  });

  test("Keuangan: kartu invoice lewat jatuh tempo dengan tautan 'Lihat semua' ke daftar berfilter overdue dan kartu keputusan", async () => {
    pasang(["Keuangan"], klien());
    const inv = await screen.findByRole("region", { name: "Invoice lewat jatuh tempo" });
    await waitFor(() => {
      expect(inv.textContent).toContain("IV-UJI-0001");
    });
    expect(inv.textContent).toContain("7invoice · total Rp");
    expect(inv.textContent).toContain("12 hari lewat");
    expect(within(inv).getByRole("link", { name: /Lihat semua/ }).getAttribute("href")).toBe("/invoice-korporat?status=overdue");
    const kep = screen.getByRole("region", { name: "Keputusan Anda, 7 hari" });
    expect(kep.textContent).toContain("Sen 2027-03-01: 11 keputusan");
    expect(kep.textContent).toContain("Verifikasi identitas15");
  });

  test("Super Admin: kartu invoice tanpa tautan ke daftar (daftar Finance-only, KEPUTUSAN-1584); tanpa kartu Keuangan", async () => {
    pasang(["Super Admin"], klien());
    const inv = await screen.findByRole("region", { name: "Invoice lewat jatuh tempo" });
    await waitFor(() => {
      expect(inv.textContent).toContain("IV-UJI-0002");
    });
    expect(within(inv).queryByRole("link")).toBeNull();
    expect(document.querySelector('a[href^="/invoice-korporat"]')).toBeNull();
    expect(screen.queryByRole("region", { name: "Keuangan" })).toBeNull();
  });

  test("negatif: galat satu kartu (keputusan, invoice) tidak menjatuhkan Beranda; kartu lain tetap tampil", async () => {
    pasang(["Keuangan"], klien({ keputusan: gagal, invoiceTerlambat: gagal }));
    expect((await screen.findByRole("region", { name: "Keputusan Anda, 7 hari" })).textContent).toContain("belum dapat dimuat");
    await waitFor(() => {
      expect(screen.getByRole("region", { name: "Invoice lewat jatuh tempo" }).textContent).toContain("belum dapat dimuat");
    });
    expect(screen.getByRole("region", { name: "Persetujuan Keuangan" }).querySelector(".bo-q__besar")?.textContent).toBe("2menunggu");
    expect(screen.getByRole("region", { name: "Keuangan" }).textContent).toContain("Mutasi menunggu keputusan3");
  });

  test("negatif: tanpa invoice lewat jatuh tempo tampil pernyataan kosong; keputusan nol tampil pernyataan kosong", async () => {
    const kosong = { as_of_date: "2027-03-01", overdue_count: 0, overdue_total_idr: 0, items: [] };
    const nol = { ...KEPUTUSAN_API, total: 0, daily_totals: [0, 0, 0, 0, 0, 0, 0] };
    pasang(["Keuangan"], klien({ invoiceTerlambat: () => ok(kosong as never), keputusan: () => ok(nol as never) }));
    await waitFor(() => {
      expect(screen.getByRole("region", { name: "Invoice lewat jatuh tempo" }).textContent).toContain("Tidak ada invoice yang lewat jatuh tempo");
    });
    expect(screen.getByRole("region", { name: "Keputusan Anda, 7 hari" }).textContent).toContain("Belum ada keputusan dalam 7 hari terakhir");
  });

  test("negatif: profil gagal (sub-peran kosong) tidak memanggil endpoint ringkasan apa pun dan tidak menampilkan kartu", () => {
    const k = klien();
    pasang([], k);
    expect(k.panggil).toEqual([]);
    expect(screen.queryByRole("region", { name: "Keputusan Anda, 7 hari" })).toBeNull();
    expect(screen.queryByRole("region", { name: "Invoice lewat jatuh tempo" })).toBeNull();
  });

  test("muat bersamaan: hanya pemuatan terbaru yang menulis hasil (token pembatalan)", async () => {
    const urutan: ((v: unknown) => void)[] = [];
    const tahan = () => new Promise((res) => urutan.push(res));
    let n = 0;
    const k = klien({
      identitas: () => {
        n += 1;
        return n === 1 ? (tahan() as never) : ok({ items: identitas(5), hasMore: false });
      },
    });
    const Pemicu = () => {
      const { muatUlang } = useAntrean();
      return (
        <button type="button" onClick={muatUlang}>
          muat
        </button>
      );
    };
    render(
      <PenyediaAntrean csrfToken="t" subPeran={["Verifikator"]} klien={k}>
        <Pemicu />
        <Beranda sekarang={() => SEKARANG} />
      </PenyediaAntrean>,
    );
    fireEvent.click(screen.getByRole("button", { name: "muat" }));
    await waitFor(() => {
      expect(screen.getByRole("region", { name: "Verifikasi identitas" }).querySelector(".bo-q__besar")?.textContent).toBe("5menunggu");
    });
    // Pemuatan pertama (lama) selesai belakangan dengan data usang: tidak boleh menimpa.
    urutan[0]?.({ ok: true, data: { items: identitas(1), hasMore: false } });
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.getByRole("region", { name: "Verifikasi identitas" }).querySelector(".bo-q__besar")?.textContent).toBe("5menunggu");
  });

  test("negatif: antrean gagal dimuat tampil pesan, bukan angka", async () => {
    pasang(["Verifikator"], klien({ identitas: gagal }));
    const kartu = await screen.findByRole("region", { name: "Verifikasi identitas" });
    await waitFor(() => {
      expect(kartu.textContent).toContain("Angka belum dapat dimuat");
    });
    expect(kartu.querySelector(".bo-q__besar")).toBeNull();
  });

  test("sub-peran tanpa antrean: ajakan memilih menu, tanpa permintaan API", () => {
    const k = klien();
    pasang(["Konten"], k);
    expect(screen.getByText("Pilih menu di atas untuk memulai.")).toBeDefined();
    expect(k.panggil).toEqual([]);
  });

  test("kartu Keputusan: garis 7 hari dengan teks pembaca layar per hari; kartu galat tanpa angka", () => {
    const perHari = ["Kam", "Jum", "Sab", "Min", "Sen", "Sel", "Rab"].map((label, i) => ({ tanggal: `2027-02-2${String(i)}`, label, jumlah: i }));
    render(<KartuKeputusan data={{ total: 21, perHari, rincian: [{ label: "Verifikasi identitas", jumlah: 21 }] }} />);
    const k = screen.getByRole("region", { name: "Keputusan Anda, 7 hari" });
    expect(k.textContent).toContain("21");
    expect(k.textContent).toContain("2027-02-26: 6 keputusan");
    expect(k.textContent).toContain("Verifikasi identitas21");
    expect(k.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
    cleanup();
    render(<KartuKeputusan data={null} />);
    expect(screen.getByRole("region", { name: "Keputusan Anda, 7 hari" }).textContent).toContain("belum dapat dimuat");
    expect(document.querySelector(".bo-q__besar")).toBeNull();
  });

});

describe("klien ringkasan Beranda (stub fetch, lewat BFF dengan token CSRF)", () => {
  const json = (status: number, badan: unknown) =>
    Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));
  const bungkus = (data: unknown) => ({ data, metadata: { request_id: "r", timestamp: "2027-03-01T00:00:00Z" } });

  test("tiga endpoint dipanggil dengan GET dan X-CSRF-Token; badan dibuka dari amplop", async () => {
    const dipanggil: string[] = [];
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      dipanggil.push(`${r.method} ${u.pathname} csrf=${r.headers.get("x-csrf-token") ?? "-"}`);
      if (u.pathname.endsWith("work-queue-summary")) return json(200, bungkus(RINGKASAN_KOSONG));
      if (u.pathname.endsWith("decision-summary")) return json(200, bungkus(KEPUTUSAN_API));
      return json(200, bungkus(INVOICE_API));
    });
    const k = buatKlienRingkasanBeranda("tok", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    expect(await k.antrean()).toMatchObject({ ok: true, data: { queues: [] } });
    expect(await k.keputusan()).toMatchObject({ ok: true, data: { total: 21 } });
    expect(await k.invoiceTerlambat()).toMatchObject({ ok: true, data: { overdue_count: 7 } });
    expect(dipanggil).toEqual([
      "GET /bff/backoffice/v1/work-queue-summary csrf=tok",
      "GET /bff/backoffice/v1/me/decision-summary csrf=tok",
      "GET /bff/backoffice/v1/overdue-invoice-summary csrf=tok",
    ]);
  });

  test("negatif: 403, 401, 503, jaringan putus, dan badan yang bentuknya salah menjadi gagal (tanpa melempar)", async () => {
    const dengan = (balas: () => Promise<Response>) =>
      buatKlienRingkasanBeranda("t", { fetch: (() => balas()) as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    for (const status of [401, 403, 503]) {
      const k = dengan(() => json(status, { error: { code: "x" } }));
      expect(await k.antrean()).toEqual({ ok: false });
      expect(await k.keputusan()).toEqual({ ok: false });
      expect(await k.invoiceTerlambat()).toEqual({ ok: false });
    }
    const putus = dengan(() => Promise.reject(new Error("putus")));
    expect(await putus.antrean()).toEqual({ ok: false });
    const salah = dengan(() => json(200, bungkus({ queues: [{ queue: "identity_verification", waiting_count: "banyak" }] })));
    expect(await salah.antrean()).toEqual({ ok: false });
    const tanpaSeri = dengan(() => json(200, bungkus({ total: 1, dates: ["2027-03-01"], daily_totals: [1] })));
    expect(await tanpaSeri.keputusan()).toEqual({ ok: false });
    const panjangBeda = dengan(() => json(200, bungkus({ ...KEPUTUSAN_API, daily_totals: [1] })));
    expect(await panjangBeda.keputusan()).toEqual({ ok: false });
    const negatif = dengan(() => json(200, bungkus({ queues: [{ queue: "finance_approval", waiting_count: -1 }] })));
    expect(await negatif.antrean()).toEqual({ ok: false });
    const kosong = dengan(() => json(200, {}));
    expect(await kosong.invoiceTerlambat()).toEqual({ ok: false });
  });

  test("pemetaan: hari pendek menurut tanggal WIB, rincian jenis, maksimal 5 invoice", () => {
    expect(["2027-03-01", "2027-02-28", "2027-02-27"].map(labelHariPendek)).toEqual(["Sen", "Min", "Sab"]);
    expect(labelHariPendek("bukan-tanggal")).toBe("");
    const kep = keputusanDariApi(KEPUTUSAN_API as never);
    expect(kep.perHari.map((h) => h.label).join(" ")).toBe("Sel Rab Kam Jum Sab Min Sen");
    expect(kep.rincian).toEqual([
      { label: "Verifikasi identitas", jumlah: 15 },
      { label: "Verifikasi perusahaan", jumlah: 6 },
    ]);
    const banyak = { ...INVOICE_API, items: Array.from({ length: 8 }, (_, i) => ({ ...INVOICE_API.items[0], b2b_invoice_id: `i${String(i)}` })) };
    expect(invoiceDariApi(banyak as never).items).toHaveLength(5);
  });
});

describe("integrasi rekanan Terganggu (US-1405 AC2: peringatan untuk admin Ruang Sehat)", () => {
  const RINGKASAN_TERGANGGU = {
    as_of: "2027-03-01T07:20:00Z",
    queues: [{ queue: "partner_integration_disrupted", waiting_count: 2, oldest_waiting_since: "2027-03-01T05:20:00Z" }],
  };

  test("muatData: Super Admin dan Verifikator yang memegang Portal Rekanan; ringkasan gagal = null; sub-peran atau aplikasi lain tanpa angka", async () => {
    const dasar = { ringkasanAntrean: () => ok(RINGKASAN_TERGANGGU as never) };
    expect((await muatData(klien(dasar), ["Verifikator"])).integrasi).toEqual({ total: 2, tertua: "2027-03-01T05:20:00Z" });
    expect((await muatData(klien(dasar), ["Super Admin"])).integrasi?.total).toBe(2);
    expect((await muatData(klien({ ringkasanAntrean: () => ok(RINGKASAN_KOSONG as never) }), ["Super Admin"])).integrasi).toEqual({ total: 0, tertua: null });
    expect((await muatData(klien({ ringkasanAntrean: gagal }), ["Verifikator"])).integrasi).toBeNull();
    expect((await muatData(klien(dasar), ["Layanan Pelanggan", "Keuangan"])).integrasi).toBeUndefined();
    expect((await muatData(klien(dasar), ["Verifikator"], () => SEKARANG, ["patient_app"])).integrasi).toBeUndefined();
  });

  test("angka tab, angka kartu Pilih aplikasi, dan kartu hanya di Beranda Portal Rekanan", async () => {
    const d: DataAntrean = { integrasi: { total: 2, tertua: null }, dimuatPada: 1 };
    expect(jumlahTab("/integrasi-rekanan", d)).toBe("2");
    expect(jumlahTab("/integrasi-rekanan", { integrasi: { total: 0, tertua: null }, dimuatPada: 1 })).toBeNull();
    expect(jumlahTab("/integrasi-rekanan", { integrasi: null, dimuatPada: 1 })).toBeNull();
    expect(menungguAplikasi("partner_portal", d)).toBe(2);
    expect(menungguAplikasi("partner_portal", { dimuatPada: 1 })).toBeNull();
    expect(saringData(d, "patient_app").integrasi).toBeUndefined();
    expect(saringData(d, "partner_portal").integrasi).toEqual({ total: 2, tertua: null });

    render(
      <PenyediaAntrean csrfToken="t" subPeran={["Super Admin"]} aplikasi={["partner_portal"]} klien={klien({ ringkasanAntrean: () => ok(RINGKASAN_TERGANGGU as never) })}>
        <Beranda sekarang={() => SEKARANG} aplikasi="partner_portal" />
      </PenyediaAntrean>,
    );
    const kartu = await screen.findByRole("region", { name: "Integrasi terganggu" });
    await waitFor(() => {
      expect(kartu.textContent).toMatch(/2rekanan/);
    });
    expect(kartu.textContent).toMatch(/Terlama 2 j 00 m/);
    expect(within(kartu).getByRole("link", { name: "Buka antrean Integrasi terganggu" }).getAttribute("href")).toBe("/integrasi-rekanan");
  });
});

describe("bo34: 'Terlama' semua kartu Beranda terhadap as_of server (bukan jam peramban)", () => {
  // Jam peramban 07.20 UTC; as_of server 06.20 UTC (satu jam lebih awal), jadi setiap lama tunggu 1 jam lebih pendek.
  const antre = (asOf: string) => ({
    as_of: asOf,
    queues: [
      { queue: "identity_verification", waiting_count: 3, oldest_waiting_since: "2027-03-01T02:20:00Z" },
      { queue: "corporate_verification", waiting_count: 1, oldest_waiting_since: "2027-03-01T04:20:00Z" },
      { queue: "finance_approval", waiting_count: 2, oldest_waiting_since: "2027-03-01T03:20:00Z" },
      { queue: "partner_integration_disrupted", waiting_count: 2, oldest_waiting_since: "2027-03-01T04:20:00Z" },
    ],
  });
  const perusahaan = [{ corporate_client_id: "pc-1", legal_name: "PT Sintetis Satu", submitted_at: "2027-03-01T04:20:00Z" }] as never[];

  async function kartuSemua(ringkasan: unknown) {
    render(
      <PenyediaAntrean csrfToken="t" subPeran={["Verifikator", "Keuangan"]} klien={klien({ ringkasanAntrean: () => ok(ringkasan as never), perusahaan: () => ok({ items: perusahaan, hasMore: false }) })}>
        <Beranda sekarang={() => SEKARANG} />
      </PenyediaAntrean>,
    );
    const nama = ["Verifikasi identitas", "Verifikasi perusahaan", "Persetujuan Keuangan", "Integrasi terganggu"];
    const hasil: Record<string, HTMLElement> = {};
    for (const n of nama) hasil[n] = await screen.findByRole("region", { name: n });
    await waitFor(() => {
      expect(hasil["Verifikasi identitas"]?.textContent).toContain("Terlama");
    });
    return hasil;
  }

  test("as_of sah: Terlama dan baris identitas, perusahaan, persetujuan, integrasi dihitung dari as_of server", async () => {
    const k = await kartuSemua(antre("2027-03-01T06:20:00Z"));
    expect(k["Verifikasi identitas"]?.textContent).toContain("Terlama 4 j 00 m"); // 06.20 - 02.20 (peramban: 5 j)
    expect(within(k["Verifikasi identitas"] ?? document.body).getAllByRole("listitem")[0]?.textContent).toContain("0 j 00 m"); // peramban: 1 j
    expect(k["Verifikasi perusahaan"]?.textContent).toContain("Terlama 2 j 00 m"); // peramban: 3 j
    expect(within(k["Verifikasi perusahaan"] ?? document.body).getAllByRole("listitem")[0]?.textContent).toContain("2 j 00 m");
    expect(k["Persetujuan Keuangan"]?.textContent).toContain("Terlama 3 j 00 m"); // peramban: 4 j
    expect(k["Integrasi terganggu"]?.textContent).toContain("Terlama 2 j 00 m"); // peramban: 3 j
  });

  test("negatif: as_of tidak sah = kembali ke jam peramban, tanpa NaN", async () => {
    const k = await kartuSemua(antre("bukan-waktu"));
    expect(k["Verifikasi identitas"]?.textContent).toContain("Terlama 5 j 00 m");
    expect(k["Verifikasi perusahaan"]?.textContent).toContain("Terlama 3 j 00 m");
    expect(k["Persetujuan Keuangan"]?.textContent).toContain("Terlama 4 j 00 m");
    expect(k["Integrasi terganggu"]?.textContent).toContain("Terlama 3 j 00 m");
    expect(document.body.textContent).not.toContain("NaN");
  });

  test("negatif: ringkasan gagal = jam peramban dari butir yang dimuat", async () => {
    render(
      <PenyediaAntrean csrfToken="t" subPeran={["Verifikator"]} klien={klien({ ringkasanAntrean: gagal })}>
        <Beranda sekarang={() => SEKARANG} />
      </PenyediaAntrean>,
    );
    const kartu = await screen.findByRole("region", { name: "Verifikasi identitas" });
    await waitFor(() => {
      expect(kartu.textContent).toContain("Terlama 3 j 00 m");
    });
    expect(within(kartu).getAllByRole("listitem")[0]?.textContent).toContain("1 j 00 m");
  });
});
