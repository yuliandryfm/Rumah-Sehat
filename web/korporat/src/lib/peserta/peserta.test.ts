import { RC } from "@rs/api-client";
import { amplop, amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { describe, expect, test } from "vitest";
import { POLA_UUIDV7, uuidv7 } from "../uuidv7.ts";
import { PESAN_SUDAH_DIUBAH, buatKlienPeserta } from "./klien.ts";
import {
  PESAN_ISIAN,
  dariDetail,
  gabungTanggal,
  galatKeIsian,
  hariIniWib,
  keIsianTambah,
  keIsianUbah,
  periksaAlasan,
  periksaIsian,
  pecahTanggal,
  rutePeserta,
  tampilNomorHp,
  tampilNomorTersamar,
  type IsianFormPeserta,
} from "./model.ts";

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";

const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

function klienDengan(status: number, badan: unknown) {
  const permintaan: Request[] = [];
  const k = buatKlienPeserta("csrf-uji", {
    basis: "http://127.0.0.1/bff",
    fetch: (masukan) => {
      permintaan.push(masukan as Request);
      return json(status, badan);
    },
  });
  return { k, permintaan };
}

const detail = {
  corporate_participant_id: ID,
  full_name: "Budi Santoso",
  email: "budi.santoso@contoh.co.id",
  phone: "+6281234567788",
  birth_date: "1990-05-17",
  employee_number: "KRY-001",
  nik_last4: null,
  active_order_count: 0,
  version: 3,
  created_at: "2026-12-07T03:00:00Z",
  updated_at: "2026-12-07T04:00:00Z",
  groups: [],
};

const sah: IsianFormPeserta = {
  full_name: "  Budi Santoso ",
  email: " budi.santoso@contoh.co.id ",
  phone: "",
  birth_day: "17",
  birth_month: "5",
  birth_year: "1990",
  employee_number: " KRY-001 ",
};

/** Acuan "hari ini" tetap supaya test tidak bergantung pada tanggal mesin. */
const HARI_INI = "2026-12-07";

describe("uuidv7 (ID idempotensi tambah peserta, KU-05)", () => {
  test("versi 7, varian 10, 48 bit waktu milidetik di depan; berurutan menurut waktu", () => {
    const a = uuidv7(1_765_000_000_000);
    const b = uuidv7(1_765_000_000_001);
    expect(a).toMatch(POLA_UUIDV7);
    expect(b).toMatch(POLA_UUIDV7);
    expect(Number.parseInt(a.replaceAll("-", "").slice(0, 12), 16)).toBe(1_765_000_000_000);
    expect(a < b).toBe(true);
    expect(uuidv7()).toMatch(POLA_UUIDV7);
  });

  test("bit versi dan varian ditimpa walau sumber acak berisi 0xff; dua panggilan berbeda", () => {
    const penuh = uuidv7(0, (b) => b.fill(0xff));
    expect(penuh).toBe("00000000-0000-7fff-bfff-ffffffffffff");
    expect(uuidv7()).not.toBe(uuidv7());
  });
});

describe("pemeriksaan isian di layar (US-1918 AC4)", () => {
  test("isian sah: tanpa galat; dipangkas, kosong menjadi null, NIK tidak pernah dikirim (AC6)", () => {
    expect(periksaIsian(sah, HARI_INI)).toEqual({});
    const t = keIsianTambah(ID, sah);
    expect(t).toEqual({
      corporate_participant_id: ID,
      full_name: "Budi Santoso",
      email: "budi.santoso@contoh.co.id",
      phone: null,
      birth_date: "1990-05-17",
      employee_number: "KRY-001",
    });
    expect("nik" in t).toBe(false);
    expect(keIsianUbah(3, sah)).toMatchObject({ version: 3, full_name: "Budi Santoso", phone: null });
    expect("nik" in keIsianUbah(3, sah)).toBe(false);
  });

  test("negatif: wajib isi, kontak kosong, panjang, dan karakter nomor induk; pesan sama dengan server, tanpa isi", () => {
    const kosong: IsianFormPeserta = {
      full_name: " ",
      email: " ",
      phone: "",
      birth_day: "",
      birth_month: "",
      birth_year: " ",
      employee_number: "",
    };
    expect(periksaIsian(kosong, HARI_INI)).toEqual({
      full_name: PESAN_ISIAN.namaWajib,
      kontak: PESAN_ISIAN.kontakWajib,
      birth_date: PESAN_ISIAN.tanggalLahirWajib,
    });
    expect(periksaIsian({ ...sah, full_name: "A".repeat(101) }).full_name).toBe(PESAN_ISIAN.namaPanjang);
    expect(periksaIsian({ ...sah, full_name: "A".repeat(100) }).full_name).toBeUndefined();
    expect(periksaIsian({ ...sah, employee_number: "K".repeat(51) }).employee_number).toBe(PESAN_ISIAN.nomorIndukPanjang);
    expect(periksaIsian({ ...sah, employee_number: "K".repeat(50) }).employee_number).toBeUndefined();
    for (const salah of ["KRY 001", "KRY#1", "Nö-1", "１２３"]) {
      expect(periksaIsian({ ...sah, employee_number: salah }).employee_number, salah).toBe(PESAN_ISIAN.nomorIndukFormat);
    }
    for (const benar of ["KRY-001", "a.b/c_d", "007"]) {
      expect(periksaIsian({ ...sah, employee_number: benar }).employee_number, benar).toBeUndefined();
    }
    // Nomor HP saja cukup sebagai kontak.
    expect(periksaIsian({ ...sah, email: "", phone: "081234567788" })).toEqual({});
    for (const p of Object.values(PESAN_ISIAN)) expect(p).not.toContain("Budi");
  });

  test("tanggal lahir (KEPUTUSAN-1487, KEPUTUSAN-1786): tanggal kalender sah, tidak di masa depan, 18 sampai 120 tahun (WIB)", () => {
    const tgl = (birth_day: string, birth_month: string, birth_year: string) =>
      periksaIsian({ ...sah, birth_day, birth_month, birth_year }, HARI_INI).birth_date;
    expect(tgl("17", "5", "1990")).toBeUndefined();
    expect(tgl("29", "2", "2004")).toBeUndefined();
    // Tepat 18 tahun hari ini (WIB) diterima; sehari lebih muda ditolak dengan pesan server (US-1907 AC13 = US-1918 AC4).
    expect(tgl("7", "12", "2008")).toBeUndefined();
    expect(tgl("8", "12", "2008")).toBe(PESAN_ISIAN.tanggalLahirDiBawahUmur);
    expect(tgl("29", "2", "2024")).toBe(PESAN_ISIAN.tanggalLahirDiBawahUmur);
    expect(tgl("7", "12", "2026")).toBe(PESAN_ISIAN.tanggalLahirDiBawahUmur);
    // Hari ini 29 Februari: batas 18 tahun = 28 Februari di tahun bukan kabisat (server `years_before`).
    const kabisat = (birth_day: string, birth_month: string, birth_year: string) =>
      periksaIsian({ ...sah, birth_day, birth_month, birth_year }, "2028-02-29").birth_date;
    expect(kabisat("28", "2", "2010")).toBeUndefined();
    expect(kabisat("1", "3", "2010")).toBe(PESAN_ISIAN.tanggalLahirDiBawahUmur);
    expect(tgl("7", "12", "1906")).toBeUndefined();
    // Negatif: belum lengkap, bukan tanggal kalender, tahun bukan 4 angka, masa depan, terlalu lama.
    for (const [h, b, t] of [
      ["17", "", "1990"],
      ["", "5", "1990"],
      ["17", "5", ""],
      ["31", "4", "1990"],
      ["29", "2", "2023"],
      ["0", "5", "1990"],
      ["17", "13", "1990"],
      ["1a", "5", "1990"],
      ["17", "5", "90"],
      ["17", "5", "19900"],
    ] as const) {
      expect(tgl(h, b, t), `${h}/${b}/${t}`).toBe(PESAN_ISIAN.tanggalLahirTidakSah);
    }
    expect(tgl("8", "12", "2026")).toBe(PESAN_ISIAN.tanggalLahirMasaDepan);
    expect(tgl("1", "1", "2027")).toBe(PESAN_ISIAN.tanggalLahirMasaDepan);
    expect(tgl("6", "12", "1906")).toBe(PESAN_ISIAN.tanggalLahirTerlaluLama);
  });

  test("gabung dan pecah tanggal: YYYY-MM-DD dengan nol di depan; bentuk lain dari server menjadi kosong", () => {
    expect(gabungTanggal(" 7", "5 ", "1990")).toBe("1990-05-07");
    expect(gabungTanggal("31", "4", "1990")).toBeNull();
    expect(pecahTanggal("1990-05-07")).toEqual({ birth_day: "7", birth_month: "5", birth_year: "1990" });
    expect(pecahTanggal("bukan tanggal")).toEqual({ birth_day: "", birth_month: "", birth_year: "" });
    expect(hariIniWib(new Date("2026-12-06T17:30:00Z"))).toBe("2026-12-07");
    expect(hariIniWib(new Date("2026-12-06T16:59:00Z"))).toBe("2026-12-06");
  });

  test("tampilan nomor HP: detail dikelompokkan, daftar tersamar dengan titik; bentuk lain apa adanya", () => {
    expect(tampilNomorHp("+6281200007788")).toBe("+62 812-0000-7788");
    expect(tampilNomorHp("+628120000778")).toBe("+62 812-0000-778");
    expect(tampilNomorHp("081200007788")).toBe("081200007788");
    expect(tampilNomorTersamar("****7788")).toBe("•••• 7788");
    expect(tampilNomorTersamar("7788")).toBe("7788");
  });

  test("galat server per isian ke formulir: `contact` menjadi galat kontak; isian tak dikenal diabaikan", () => {
    expect(galatKeIsian({ contact: "Isi email atau nomor HP", nik: "x", $: "y" })).toEqual({ kontak: "Isi email atau nomor HP" });
    expect(galatKeIsian({ email: "Email tidak valid", contact: "Isi email atau nomor HP", phone: "P" })).toEqual({
      kontak: "Isi email atau nomor HP",
      email: "Email tidak valid",
      phone: "P",
    });
    expect(galatKeIsian({ kontak: "dari luar" })).toEqual({});
  });

  test("formulir ubah diisi dari detail; nilai kosong menjadi teks kosong", () => {
    expect(dariDetail({ ...detail, email: null, employee_number: null })).toEqual({
      full_name: "Budi Santoso",
      email: "",
      phone: "+6281234567788",
      birth_day: "17",
      birth_month: "5",
      birth_year: "1990",
      employee_number: "",
    });
  });

  test("alasan hapus (KEPUTUSAN-1453): 1-500 karakter setelah dipangkas, tanpa karakter kontrol", () => {
    expect(periksaAlasan("Karyawan sudah tidak bekerja di perusahaan")).toBeNull();
    expect(periksaAlasan("é".repeat(500))).toBeNull();
    expect(periksaAlasan("")).toBe(PESAN_ISIAN.alasanWajib);
    expect(periksaAlasan("   ")).toBe(PESAN_ISIAN.alasanWajib);
    expect(periksaAlasan("a".repeat(501))).toBe(PESAN_ISIAN.alasanPanjang);
    expect(periksaAlasan("baris\nbaru")).toBe(PESAN_ISIAN.alasanPanjang);
    expect(periksaAlasan("tab\tdi tengah")).toBe(PESAN_ISIAN.alasanPanjang);
  });

  test("rute detail di-encode (ID dari server tidak dapat membentuk jalur lain)", () => {
    expect(rutePeserta(ID)).toBe(`/peserta/${ID}`);
    expect(rutePeserta("../x?y")).toBe("/peserta/..%2Fx%3Fy");
  });
});

describe("klien peserta lewat BFF", () => {
  test("daftar: GET dengan limit 20 dan q bila ada; cursor diteruskan; halaman dibaca dari amplop", async () => {
    const { k, permintaan } = klienDengan(
      200,
      amplopDaftar([{ corporate_participant_id: ID, full_name: "Budi Santoso", email_masked: "b***@contoh.co.id" }], {
        has_more: true,
        next_cursor: "k2",
      }),
    );
    const h = await k.daftar();
    expect(h.ok && h.data.items).toHaveLength(1);
    expect(h.ok && h.data.nextCursor).toBe("k2");
    expect(permintaan[0]?.url).toBe("http://127.0.0.1/bff/v1/corporate/participants?limit=20");
    expect(permintaan[0]?.headers.get("x-csrf-token")).toBe("csrf-uji");
    await k.daftar({ q: "budi s", cursor: "k2" });
    const u = new URL(permintaan[1]?.url ?? "");
    expect(u.searchParams.get("q")).toBe("budi s");
    expect(u.searchParams.get("cursor")).toBe("k2");
    expect(u.searchParams.get("limit")).toBe("20");
    await k.daftar({ q: "" });
    expect(new URL(permintaan[2]?.url ?? "").searchParams.has("q")).toBe(false);
  });

  test("detail: tanpa cache peramban (no-store, KEPUTUSAN-1422); ID di path", async () => {
    const { k, permintaan } = klienDengan(200, amplop(detail));
    const h = await k.detail(ID);
    expect(h.ok && h.data.full_name).toBe("Budi Santoso");
    expect(permintaan[0]?.url).toBe(`http://127.0.0.1/bff/v1/corporate/participants/${ID}`);
    expect(permintaan[0]?.cache).toBe("no-store");
  });

  test("tambah: 201 = baru, 200 = kiriman ulang yang mengembalikan peserta yang sama (KU-05)", async () => {
    const baru = klienDengan(201, amplop(detail));
    const isian = keIsianTambah(ID, sah);
    const h = await baru.k.tambah(isian);
    expect(h.ok && h.data.baru).toBe(true);
    expect(baru.permintaan[0]?.method).toBe("POST");
    expect(await baru.permintaan[0]?.json()).toEqual(isian);
    const ulang = klienDengan(200, amplop(detail));
    const h2 = await ulang.k.tambah(isian);
    expect(h2.ok && h2.data.baru).toBe(false);
  });

  test("negatif: 409 3126 ganda = pesan per isian tanpa data peserta lain; 422 1001 per isian", async () => {
    const ganda = klienDengan(
      409,
      amplopGalat(RC.pesertaDuplikat, [
        { field: "email", code: "duplicate", message: "Email sudah dipakai peserta lain di perusahaan Anda" },
        { field: "employee_number", code: "duplicate", message: "Nomor induk karyawan sudah dipakai peserta lain di perusahaan Anda" },
      ]),
    );
    const h = await ganda.k.tambah(keIsianTambah(ID, sah));
    expect(h.ok).toBe(false);
    if (!h.ok) {
      expect(h.kode).toBe(RC.pesertaDuplikat);
      expect(h.isian).toEqual({
        email: "Email sudah dipakai peserta lain di perusahaan Anda",
        employee_number: "Nomor induk karyawan sudah dipakai peserta lain di perusahaan Anda",
      });
      expect(h.pesan).toContain("sudah dipakai peserta lain");
    }
    const tidakValid = klienDengan(
      422,
      amplopGalat(RC.dataTidakValid, [{ field: "phone", code: "invalid_format", message: "Nomor HP harus diawali +62 atau 0" }]),
    );
    const h2 = await tidakValid.k.ubah(ID, keIsianUbah(1, sah));
    expect(!h2.ok && h2.isian).toEqual({ phone: "Nomor HP harus diawali +62 atau 0" });
    expect(!h2.ok && h2.pesan).toBe("Periksa isian yang ditandai lalu coba lagi.");
  });

  test("negatif: ubah PUT dengan version; 409 3127 = pesan muat ulang (AC9), tanpa galat per isian", async () => {
    const { k, permintaan } = klienDengan(409, amplopGalat(RC.pesertaSudahDiubah));
    const h = await k.ubah(ID, keIsianUbah(2, sah));
    expect(permintaan[0]?.method).toBe("PUT");
    expect(permintaan[0]?.url).toBe(`http://127.0.0.1/bff/v1/corporate/participants/${ID}`);
    expect(await permintaan[0]?.json()).toMatchObject({ version: 2 });
    expect(!h.ok && h.kode).toBe(RC.pesertaSudahDiubah);
    expect(!h.ok && h.pesan).toBe(PESAN_SUDAH_DIUBAH);
    expect(!h.ok && h.isian).toEqual({});
  });

  test("hapus: POST .../delete dengan delete_reason; 404 = tidak ditemukan atau sudah dihapus", async () => {
    const ok = klienDengan(200, amplop({ corporate_participant_id: ID, deleted_at: "2026-12-07T05:00:00Z" }));
    expect((await ok.k.hapus(ID, "Karyawan sudah tidak bekerja di perusahaan")).ok).toBe(true);
    expect(ok.permintaan[0]?.url).toBe(`http://127.0.0.1/bff/v1/corporate/participants/${ID}/delete`);
    expect(await ok.permintaan[0]?.json()).toEqual({ delete_reason: "Karyawan sudah tidak bekerja di perusahaan" });
    const hilang = klienDengan(404, amplopGalat(RC.tidakDitemukan));
    const h = await hilang.k.hapus(ID, "x");
    expect(!h.ok && h.pesan).toBe("Peserta tidak ditemukan atau sudah dihapus.");
  });

  test("negatif: jaringan putus = 503 tanpa melempar; 403 perusahaan belum Aktif tetap 403", async () => {
    const k = buatKlienPeserta("c", { basis: "http://127.0.0.1/bff", fetch: () => Promise.reject(new Error("putus")) });
    const h = await k.tambah(keIsianTambah(ID, sah));
    expect(!h.ok && h.status).toBe(503);
    expect(!h.ok && h.isian).toEqual({});
    const belumAktif = klienDengan(403, amplopGalat(RC.tidakDiizinkan));
    const h2 = await belumAktif.k.daftar();
    expect(!h2.ok && h2.status).toBe(403);
  });
});
