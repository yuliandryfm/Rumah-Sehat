// CR-051 P5: uji ujung ke ujung impor peserta CSV dan XLSX web korporat di peramban sungguhan, dari sisi HR (US-1907 slice 2;
// KR-30-KR-32 ke daftar peserta perusahaan, KEPUTUSAN-1431, KEPUTUSAN-1433).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-impor.spec.ts` (stack sekali pakai yang sama dengan
// korporat-peserta.spec.ts; KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Skenario berurutan dan berbagi
// keadaan (dua perusahaan Aktif, grup dan peserta sintetis), mode serial. Semua data sintetis (domain `uji.invalid`,
// nama tanpa orang nyata; ADR-028 Konsekuensi, TD-144). Rahasia uji hanya di memori proses, tidak dicetak.
// Cuplikan layar untuk tinjauan visual hanya bila E2E_CUPLIKAN_IMPOR diisi (direktori lokal).

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { LABEL_DOKUMEN, aktivasiDariEmail, dataPerusahaan, daftarPerusahaan, masuk, masukPertama, unggahDokumen } from "./lib/alur.ts";
import { bff, rc } from "./lib/bff.ts";
import { buatAdmin, emailAcak, passwordAcak, uuidv7 } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";
import { bukuKerja, serialExcel, type Sel } from "./lib/xlsx.ts";

test.describe.configure({ mode: "serial" });

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let halamanA: Page;
let halamanB: Page;
let idGrupA = "";
let idGrupB = "";
const GRUP_A = "Divisi Gudang Uji";

// Email sintetis per run (database sekali pakai, tetapi acak supaya tidak bergantung urutan).
const EMAIL = {
  budi: emailAcak("impor-budi"),
  ani: emailAcak("impor-ani"),
  dewi: emailAcak("impor-dewi"),
  lain: emailAcak("impor-lain"),
};

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/** Perusahaan Aktif dengan satu HR yang sudah masuk (persiapan, bukan skenario; alurnya diuji di korporat-cr021). */
async function perusahaanAktif(browser: Browser, verifikator: Page, huruf: string): Promise<Page> {
  const data = dataPerusahaan(huruf);
  const hr = akunBaru(data.emailHr, passwordAcak());
  const p = await konteksBaru(browser, true);
  await p.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(p, data);
  await aktivasiDariEmail(p, hr, emailTerpakai);
  await masukPertama(p, E2E.korporat(), hr);
  await p.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(p, label, 70 + i * 35);
  await verifikator.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await verifikator.getByRole("button", { name: `Buka pengajuan ${data.namaBadan}` }).click();
  await verifikator.getByRole("region", { name: "Detail perusahaan" }).getByRole("button", { name: "Setujui" }).click();
  await expect(verifikator.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();
  return p;
}

async function buatGrup(p: Page, nama: string): Promise<string> {
  const id = uuidv7();
  const r = await bff(p, "POST", "/v1/corporate/participant-groups", { corporate_participant_group_id: id, name: nama });
  expect(r.status, r.teks).toBe(201);
  return id;
}

async function tambahPeserta(p: Page, nama: string, email: string): Promise<string> {
  const id = uuidv7();
  const r = await bff(p, "POST", "/v1/corporate/participants", { corporate_participant_id: id, full_name: nama, email, birth_date: "1990-05-17" });
  expect(r.status, r.teks).toBe(201);
  return id;
}

/** Panggilan BFF berbadan CSV mentah dari halaman (cookie sesi + token CSRF), seperti klien impor. */
async function bffCsv(p: Page, jalur: string, isi: string, contentType = "text/csv"): Promise<{ status: number; teks: string }> {
  return p.evaluate(
    async ({ jalur, isi, contentType }) => {
      const sesi = (await (await fetch("/auth/session", { credentials: "same-origin" })).json()) as { data?: { csrf_token?: string } };
      const r = await fetch(`/bff${jalur}`, {
        method: "POST",
        credentials: "same-origin",
        headers: { "x-csrf-token": sesi.data?.csrf_token ?? "", "content-type": contentType },
        body: isi,
      });
      return { status: r.status, teks: await r.text() };
    },
    { jalur, isi, contentType },
  );
}

async function jumlahAnggota(p: Page, idGrup: string): Promise<number> {
  const r = await bff(p, "GET", `/v1/corporate/participant-groups/${idGrup}`);
  expect(r.status, r.teks).toBe(200);
  return (JSON.parse(r.teks) as { data: { member_count: number } }).data.member_count;
}

async function jumlahPeserta(p: Page): Promise<number> {
  const r = await bff(p, "GET", "/v1/corporate/participants?limit=100");
  expect(r.status, r.teks).toBe(200);
  return (JSON.parse(r.teks) as { data: { items: unknown[] } }).data.items.length;
}

async function foto(p: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN_IMPOR"];
  if (dir === undefined || dir === "") return;
  await p.addStyleTag({ content: '*{font-family:"Liberation Sans",Arial,sans-serif !important}' });
  // Tinggi jendela setinggi isi (bukan fullPage, yang menggambar ulang kepala dan menu samping sticky di tengah gambar).
  const tinggi = await p.evaluate(() => document.documentElement.scrollHeight);
  const ukuran = p.viewportSize() ?? { width: 1280, height: 900 };
  await p.setViewportSize({ width: 1440, height: Math.min(Math.max(900, tinggi), 2400) });
  await p.screenshot({ path: `${dir}/${nama}.png` });
  await p.setViewportSize(ukuran);
}

/** Berkas uji: BOM UTF-8, pemisah titik koma, kolom NIK dan kolom lain, satu baris rumus, satu galat, satu ganda. */
function berkasUtama(): string {
  return (
    "﻿nama;email;nomor_hp;tanggal_lahir;nomor_induk_karyawan;nik;catatan\r\n" +
    `Budi Santoso Uji;${EMAIL.budi};081234567701;1988-03-14;KRY-101;3200000000000001;x\r\n` +
    `Ani L. Uji;${EMAIL.ani.toUpperCase()};;1990-05-17;;;\r\n` +
    `"=HYPERLINK(""http://jahat.invalid"")";rumus@uji.invalid;;1990-01-01;;;\r\n` +
    "Citra Uji;bukan-email;;1991-01-01;;;\r\n" +
    `Dewi Anggraini Uji;${EMAIL.dewi};0812-3456-7701;1992-02-02;;;\r\n`
  );
}

const JENIS_XLSX = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

const pilihBerkas = (p: Page, nama: string, isi: string | Buffer) =>
  p.getByLabel("Pilih berkas Excel atau CSV").setInputFiles({
    name: nama,
    mimeType: nama.endsWith(".xlsx") ? JENIS_XLSX : "text/csv",
    buffer: typeof isi === "string" ? Buffer.from(isi, "utf8") : isi,
  });

/** Panggilan BFF berbadan biner (XLSX) dari halaman; isi dikirim sebagai base64 lalu didekode di peramban. */
async function bffBerkas(p: Page, jalur: string, isi: Buffer, contentType = JENIS_XLSX): Promise<{ status: number; teks: string }> {
  return p.evaluate(
    async ({ jalur, b64, contentType }) => {
      const sesi = (await (await fetch("/auth/session", { credentials: "same-origin" })).json()) as { data?: { csrf_token?: string } };
      const biner = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
      const r = await fetch(`/bff${jalur}`, {
        method: "POST",
        credentials: "same-origin",
        headers: { "x-csrf-token": sesi.data?.csrf_token ?? "", "content-type": contentType },
        body: biner,
      });
      return { status: r.status, teks: await r.text() };
    },
    { jalur, b64: isi.toString("base64"), contentType },
  );
}

const t = (teks: string): Sel => ({ teks });
const HEADER_XLSX: Sel[] = [t("nama"), t("email"), t("nomor_hp"), t("tanggal_lahir"), t("nomor_induk_karyawan")];

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  const verifikator = await buatAdmin("verifikator-impor", ["verifier"]);
  const vp = await konteksBaru(browser);
  await masuk(vp, E2E.backoffice(), verifikator.akun);
  halamanA = await perusahaanAktif(browser, vp, "V");
  halamanB = await perusahaanAktif(browser, vp, "W");
  idGrupA = await buatGrup(halamanA, GRUP_A);
  idGrupB = await buatGrup(halamanB, "Grup Perusahaan Lain Uji");
  await tambahPeserta(halamanA, "Ani Lestari Uji", EMAIL.ani);
  // Perusahaan B punya peserta dengan email yang sama dengan baris berkas A: bukan padanan (isolasi tenant).
  await tambahPeserta(halamanB, "Peserta Lain Uji", EMAIL.budi);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("IM-1: tombol 'Impor dari berkas' di Peserta membuka wizard; langkah 1 berisi templat, kolom, dan pilihan grup", async () => {
  await halamanA.goto(`${E2E.korporat()}/peserta`);
  await halamanA.getByRole("link", { name: "Impor dari berkas" }).click();
  await halamanA.waitForURL(/\/peserta\/impor$/);
  await expect(halamanA.getByRole("heading", { level: 1, name: "Impor peserta" })).toBeVisible();
  await expect(halamanA.getByRole("list", { name: "Langkah impor peserta" })).toBeVisible();
  await expect(halamanA.getByRole("button", { name: "Unduh templat CSV" })).toBeVisible();
  await expect(halamanA.getByRole("complementary", { name: "Kolom di berkas" })).toContainText("nomor_induk_karyawan");
  const pilihGrup = halamanA.getByLabel("Masukkan ke grup (opsional)");
  await expect(pilihGrup).toBeEnabled();
  await pilihGrup.click();
  await expect(halamanA.getByRole("option", { name: GRUP_A })).toHaveCount(1);
  await expect(halamanA.getByRole("option", { name: "Grup Perusahaan Lain Uji" })).toHaveCount(0);
  await pilihGrup.press("Escape");
  await foto(halamanA, "1-pilih-berkas");
  // Templat diunduh dari browser (Blob), header persis.
  const unduhan = halamanA.waitForEvent("download");
  await halamanA.getByRole("button", { name: "Unduh templat CSV" }).click();
  const d = await unduhan;
  expect(d.suggestedFilename()).toBe("templat-peserta-ruang-sehat.csv");
  // Excel lama (.xls) ditolak di layar tanpa permintaan; .xlsx diterima.
  await pilihBerkas(halamanA, "peserta.xls", Buffer.from([0xd0, 0xcf, 0x11, 0xe0]));
  await expect(halamanA.locator(".rs-field__error")).toContainText("Format Excel lama (.xls) tidak didukung");
  await foto(halamanA, "1b-berkas-xls-ditolak");
});

test("IM-2: pratinjau berkas BOM + titik koma: ringkasan, galat per baris tanpa isi sel, NIK dibuang; konfirmasi ke grup (AC1-AC6, AC10, AC12)", async () => {
  const sebelum = await jumlahPeserta(halamanA);
  await pilihBerkas(halamanA, "karyawan-gudang.csv", berkasUtama());
  await halamanA.getByLabel("Masukkan ke grup (opsional)").click();
  await halamanA.getByRole("option", { name: GRUP_A }).click();
  await halamanA.getByRole("button", { name: "Periksa berkas" }).click();
  await expect(halamanA.getByRole("heading", { name: "Periksa hasil" })).toBeVisible();
  const ringkas = halamanA.getByRole("list", { name: "Ringkasan hasil pemeriksaan" });
  await expect(ringkas.getByRole("listitem")).toHaveText([/Peserta baru\s*1/, /Sudah terdaftar\s*1/, /Perlu diperbaiki\s*2/, /Ganda\s*1/]);
  await expect(halamanA.getByText(/2 peserta akan dimasukkan ke grup/)).toBeVisible();
  await expect(halamanA.getByText("Kolom NIK belum dapat diisi lewat impor dan tidak disimpan. 1 kolom lain tidak dikenali dan tidak disimpan.")).toBeVisible();
  const tabel = halamanA.getByRole("table", { name: "Hasil pemeriksaan per baris berkas" });
  await expect(tabel.getByRole("row")).toHaveCount(6);
  await expect(tabel).toContainText("Berbeda dari data tersimpan (nama); data tersimpan tidak diubah");
  await expect(tabel).toContainText("Nama formatnya tidak sesuai");
  await expect(tabel).toContainText("Email formatnya tidak sesuai");
  await expect(tabel).toContainText("Nomor HP sama dengan baris 2");
  const isi = (await halamanA.locator("main").textContent()) ?? "";
  for (const mentah of ["HYPERLINK", "jahat", "bukan-email", "3200000000000001", "Citra Uji", EMAIL.budi]) expect(isi).not.toContain(mentah);
  await foto(halamanA, "2-periksa-hasil");
  // Pratinjau tidak menyimpan apa pun.
  expect(await jumlahPeserta(halamanA)).toBe(sebelum);
  expect(await jumlahAnggota(halamanA, idGrupA)).toBe(0);
  await halamanA.getByRole("button", { name: "Tidak diimpor" }).click();
  await expect(tabel.getByRole("row")).toHaveCount(4);
  await foto(halamanA, "2b-saring-tidak-diimpor");

  await halamanA.getByRole("button", { name: "Impor 1 peserta baru" }).click();
  await expect(halamanA.getByRole("heading", { name: "Impor selesai" })).toBeVisible();
  await expect(halamanA.getByText(/1 peserta baru ditambahkan ke daftar peserta\. 2 peserta dimasukkan ke grup/)).toBeVisible();
  await foto(halamanA, "3-selesai");
  expect(await jumlahPeserta(halamanA)).toBe(sebelum + 1);
  expect(await jumlahAnggota(halamanA, idGrupA)).toBe(2);
  // Perusahaan B tidak tersentuh.
  expect(await jumlahPeserta(halamanB)).toBe(1);
  expect(await jumlahAnggota(halamanB, idGrupB)).toBe(0);
  await halamanA.getByRole("link", { name: "Lihat anggota grup" }).click();
  await halamanA.waitForURL(new RegExp(`/peserta/grup/${idGrupA}$`));
});

test("IM-3: unggah ulang berkas yang sama: semua sudah terdaftar dan sudah anggota, tombol impor nonaktif dengan alasan (KEPUTUSAN-1433)", async () => {
  await halamanA.goto(`${E2E.korporat()}/peserta/impor`);
  await pilihBerkas(halamanA, "karyawan-gudang.csv", berkasUtama());
  await halamanA.getByLabel("Masukkan ke grup (opsional)").click();
  await halamanA.getByRole("option", { name: GRUP_A }).click();
  await halamanA.getByRole("button", { name: "Periksa berkas" }).click();
  const ringkas = halamanA.getByRole("list", { name: "Ringkasan hasil pemeriksaan" });
  await expect(ringkas.getByRole("listitem")).toHaveText([/Peserta baru\s*0/, /Sudah terdaftar\s*2/, /Perlu diperbaiki\s*2/, /Ganda\s*1/]);
  await expect(halamanA.getByRole("button", { name: "Impor peserta" })).toBeDisabled();
  await expect(halamanA.getByText("Tidak ada peserta baru atau anggota grup baru di berkas ini.")).toBeVisible();
  await expect(halamanA.getByText(`Semua peserta di berkas ini sudah menjadi anggota grup ${GRUP_A}.`)).toBeVisible();
  await foto(halamanA, "4-tanpa-perubahan");
});

test("IM-4: data berubah sejak pratinjau (3132): pratinjau diperbarui otomatis lalu konfirmasi berhasil", async () => {
  await halamanA.goto(`${E2E.korporat()}/peserta/impor`);
  const email = emailAcak("impor-eka");
  await pilihBerkas(halamanA, "eka.csv", `nama,email,tanggal_lahir\r\nEka Prasetyo Uji,${email},1993-03-03\r\nFajar Uji,${emailAcak("impor-fajar")},1994-04-04\r\n`);
  await halamanA.getByRole("button", { name: "Periksa berkas" }).click();
  await expect(halamanA.getByRole("button", { name: "Impor 2 peserta baru" })).toBeVisible();
  // HR lain menambah Eka lewat formulir di antara pratinjau dan konfirmasi.
  await tambahPeserta(halamanA, "Eka Prasetyo Uji", email);
  await halamanA.getByRole("button", { name: "Impor 2 peserta baru" }).click();
  await expect(halamanA.getByText("Pratinjau diperbarui")).toBeVisible();
  await expect(halamanA.getByRole("list", { name: "Ringkasan hasil pemeriksaan" }).getByRole("listitem").first()).toHaveText(/Peserta baru\s*1/);
  await foto(halamanA, "5-pratinjau-diperbarui");
  await halamanA.getByRole("button", { name: "Impor 1 peserta baru" }).click();
  await expect(halamanA.getByRole("heading", { name: "Impor selesai" })).toBeVisible();
});

test("IM-5: negatif lewat BFF: grup perusahaan lain 404 3001; bukan CSV 415; lebih dari 2 MB 413; berkas rusak 422 file", async () => {
  const csv = `nama,email,tanggal_lahir\r\nGita Uji,${EMAIL.lain},1990-01-01\r\n`;
  let r = await bffCsv(halamanA, `/v1/corporate/participant-import-previews?participant_group_id=${idGrupB}`, csv);
  expect([r.status, rc(r.teks)]).toEqual([404, RC.tidakDitemukan]);
  r = await bffCsv(halamanA, `/v1/corporate/participant-imports?participant_import_id=${uuidv7()}&preview_version=${"0".repeat(64)}&participant_group_id=${idGrupB}`, csv);
  expect([r.status, rc(r.teks)]).toEqual([404, RC.tidakDitemukan]);
  r = await bffCsv(halamanA, "/v1/corporate/participant-import-previews", "{}", "application/json");
  expect([r.status, rc(r.teks)]).toEqual([415, RC.jenisBerkasTidakDidukung]);
  r = await bffCsv(halamanA, "/v1/corporate/participant-import-previews", `nama,email,tanggal_lahir\r\n${"x".repeat(2_097_152)}`);
  expect(r.status).toBe(413);
  r = await bffCsv(halamanA, "/v1/corporate/participant-import-previews", 'nama,email,tanggal_lahir\r\n"Gita,a@uji.invalid,1990-01-01\r\n');
  expect([r.status, rc(r.teks)]).toEqual([422, RC.dataTidakValid]);
  expect(r.teks).toContain('"code":"malformed"');
  expect(await jumlahAnggota(halamanB, idGrupB)).toBe(0);
  // Galat berkas dari server tampil di layar langkah 1.
  await halamanA.goto(`${E2E.korporat()}/peserta/impor`);
  await pilihBerkas(halamanA, "rusak.csv", "kolom1;kolom2\r\na;b\r\n");
  await halamanA.getByRole("button", { name: "Periksa berkas" }).click();
  await expect(halamanA.getByText(/Baris pertama harus berisi kolom nama/)).toBeVisible();
  await foto(halamanA, "6-galat-berkas");
});

test("IM-6: impor dari Excel .xlsx lewat layar: lembar pertama, tanggal sel Excel, nomor baris lembar, galat tanpa isi sel (AC1, AC2, AC4, AC12)", async () => {
  await halamanA.goto(`${E2E.korporat()}/peserta/impor`);
  await expect(halamanA.getByText("Berkas .xlsx atau .csv, paling besar 2 MB")).toBeVisible();
  const sebelum = await jumlahPeserta(halamanA);
  const emailHana = emailAcak("impor-hana");
  const buku = bukuKerja([
    HEADER_XLSX,
    [t("Hana Pertiwi Uji"), t(emailHana), t("081234567791"), { tanggal: serialExcel(1990, 1, 1) }, t("KRY-301")],
    [],
    [t("Indra Uji"), t("bukan-email-xlsx"), null, { tanggal: serialExcel(1991, 2, 3) }, null],
    [t("Joko Uji"), t(emailAcak("impor-joko")), null, t("1992-03-04"), { angka: 87654 }],
  ]);
  await pilihBerkas(halamanA, "karyawan.xlsx", buku);
  await expect(halamanA.getByText("karyawan.xlsx")).toBeVisible();
  await halamanA.getByRole("button", { name: "Periksa berkas" }).click();
  const ringkas = halamanA.getByRole("list", { name: "Ringkasan hasil pemeriksaan" });
  await expect(ringkas.getByRole("listitem")).toHaveText([/Peserta baru\s*2/, /Sudah terdaftar\s*0/, /Perlu diperbaiki\s*1/, /Ganda\s*0/]);
  const tabel = halamanA.getByRole("table", { name: "Hasil pemeriksaan per baris berkas" });
  // Baris lembar 4 (baris 3 kosong) disebut dengan nomor lembarnya.
  await expect(tabel.getByRole("row").filter({ hasText: "Email formatnya tidak sesuai" })).toContainText("4");
  const isi = (await halamanA.locator("main").textContent()) ?? "";
  expect(isi).not.toContain("bukan-email-xlsx");
  await foto(halamanA, "7-xlsx-periksa-hasil");
  await halamanA.getByRole("button", { name: "Impor 2 peserta baru" }).click();
  await expect(halamanA.getByRole("heading", { name: "Impor selesai" })).toBeVisible();
  expect(await jumlahPeserta(halamanA)).toBe(sebelum + 2);
  // Tanggal sel Excel tersimpan sebagai tanggal yang benar, nomor induk angka utuh (detail peserta).
  const r = await bff(halamanA, "GET", "/v1/corporate/participants?limit=100");
  const daftar = (JSON.parse(r.teks) as { data: { items: { corporate_participant_id: string; full_name: string }[] } }).data.items;
  const detail = async (nama: string) => {
    const id = daftar.find((x) => x.full_name === nama)?.corporate_participant_id ?? "";
    const d = await bff(halamanA, "GET", `/v1/corporate/participants/${id}`);
    expect(d.status, d.teks).toBe(200);
    return (JSON.parse(d.teks) as { data: { birth_date: string; phone: string | null; employee_number: string | null } }).data;
  };
  const hana = await detail("Hana Pertiwi Uji");
  expect([hana.birth_date, hana.phone, hana.employee_number]).toEqual(["1990-01-01", "+6281234567791", "KRY-301"]);
  expect((await detail("Joko Uji")).employee_number).toBe("87654");
});

test("IM-7: negatif XLSX: rusak, zip bomb kecil, amplifikasi gaya, bermakro 422 file; lebih dari 2 MB 413; XLS lama 415; pesan galat tampil di layar (AC3, AC11)", async () => {
  const sebelum = await jumlahPeserta(halamanA);
  const baris = [HEADER_XLSX, [t("Kiki Uji"), t(emailAcak("impor-kiki")), null, t("1990-01-01"), null]];
  const sah = bukuKerja(baris);
  const pratinjau = "/v1/corporate/participant-import-previews";
  const kode = (teks: string) => (JSON.parse(teks) as { metadata: { errors?: { field: string; code: string }[] } }).metadata.errors ?? [];

  let r = await bffBerkas(halamanA, pratinjau, sah.subarray(0, Math.floor(sah.length / 2)));
  expect([r.status, rc(r.teks)]).toEqual([422, RC.dataTidakValid]);
  expect(kode(r.teks)).toEqual([expect.objectContaining({ field: "file", code: "xlsx_malformed" })]);
  // 64 MiB nol terkompresi menjadi puluhan KB: ditolak sebelum lembar diurai.
  const bom = bukuKerja(baris, [{ nama: "xl/media/bom.bin", isi: Buffer.alloc(64 * 1024 * 1024) }]);
  expect(bom.length).toBeLessThan(200_000);
  r = await bffBerkas(halamanA, pratinjau, bom);
  expect([r.status, ...kode(r.teks).map((e) => e.code)]).toEqual([422, "archive_limit"]);
  // Amplifikasi gaya (review keamanan US-1907): kode format angka panjang dirujuk 20.000 `<xf>`, berkas kecil.
  const gaya = `<?xml version="1.0"?><styleSheet><numFmts><numFmt numFmtId="164" formatCode="${"Ab9".repeat(20_000)}"/></numFmts><cellXfs>${'<xf numFmtId="164"/>'.repeat(20_000)}</cellXfs></styleSheet>`;
  r = await bffBerkas(halamanA, pratinjau, bukuKerja(baris, [{ nama: "lain/styles.xml", isi: Buffer.from(gaya) }]));
  expect([r.status, ...kode(r.teks).map((e) => e.code)]).toEqual([422, "archive_limit"]);
  r = await bffBerkas(halamanA, pratinjau, bukuKerja(baris, [{ nama: "xl/vbaProject.bin", isi: Buffer.from("vba") }]));
  expect([r.status, ...kode(r.teks).map((e) => e.code)]).toEqual([422, "xlsx_macro"]);
  const besar = Buffer.concat([sah, Buffer.alloc(2_097_152)]);
  r = await bffBerkas(halamanA, pratinjau, besar);
  expect(r.status).toBe(413);
  r = await bffBerkas(halamanA, pratinjau, Buffer.from([0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1, 0, 0]));
  expect([r.status, rc(r.teks)]).toEqual([415, RC.jenisBerkasTidakDidukung]);
  expect(await jumlahPeserta(halamanA)).toBe(sebelum);

  // Zip bomb lewat layar: pesan server tampil di langkah 1, tidak ada yang tersimpan.
  await halamanA.goto(`${E2E.korporat()}/peserta/impor`);
  await pilihBerkas(halamanA, "bom.xlsx", bom);
  await halamanA.getByRole("button", { name: "Periksa berkas" }).click();
  await expect(halamanA.getByText(/Isi berkas Excel terlalu besar setelah dibuka/)).toBeVisible();
  await foto(halamanA, "8-xlsx-zip-bomb");
  expect(await jumlahPeserta(halamanA)).toBe(sebelum);
});

/**
 * Tanggal lahir `YYYY-MM-DD` berjarak `tahun` tahun ditambah `hari` hari dari hari ini menurut WIB (acuan server,
 * KEPUTUSAN-1786). Sengaja tidak tepat di hari ulang tahun ke-18 (diuji di test Rust), supaya pergantian tanggal saat
 * test berjalan tidak membalik hasil.
 */
function lahirRelatif(tahun: number, hari: number): { iso: string; t: number; b: number; h: number } {
  const hariIni = new Intl.DateTimeFormat("en-CA", { timeZone: "Asia/Jakarta", year: "numeric", month: "2-digit", day: "2-digit" }).format(new Date());
  const [t = 0, b = 1, h = 1] = hariIni.split("-").map(Number);
  const d = new Date(Date.UTC(t - tahun, b - 1, h + hari));
  return { iso: d.toISOString().slice(0, 10), t: d.getUTCFullYear(), b: d.getUTCMonth() + 1, h: d.getUTCDate() };
}

/** Cuplikan 1440 dan 390 px untuk tinjauan visual; hanya bila E2E_CUPLIKAN_IMPOR diisi. */
async function fotoDuaUkuran(p: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN_IMPOR"];
  if (dir === undefined || dir === "") return;
  await p.addStyleTag({ content: '*{font-family:"Liberation Sans",Arial,sans-serif !important}' });
  const ukuran = p.viewportSize() ?? { width: 1280, height: 900 };
  for (const lebar of [1440, 390]) {
    await p.setViewportSize({ width: lebar, height: 900 });
    const tinggi = await p.evaluate(() => document.documentElement.scrollHeight);
    await p.setViewportSize({ width: lebar, height: Math.min(Math.max(900, tinggi), 3200) });
    await p.screenshot({ path: `${dir}/${nama}-${String(lebar)}.png` });
  }
  await p.setViewportSize(ukuran);
}

test("IM-8: negatif usia dan jebakan Excel (AC13, KEPUTUSAN-1783/1786, TD-742): baris di bawah 18 tahun, sel angka di nomor_hp dan tanggal_lahir, angka 16 digit ditolak per baris tanpa isi sel; hanya baris 18 tahun lebih yang diimpor", async () => {
  await halamanA.goto(`${E2E.korporat()}/peserta/impor`);
  const panduan = halamanA.getByRole("complementary", { name: "Kolom di berkas" });
  await expect(panduan).toContainText("Peserta harus berusia 18 tahun atau lebih.");
  await expect(panduan).toContainText("format kolom ini sebagai Teks di Excel agar angka 0 di depan tidak hilang");
  const sebelum = await jumlahPeserta(halamanA);
  const remaja = lahirRelatif(18, 30);
  const dewasa = lahirRelatif(18, -1);
  const buku = bukuKerja([
    HEADER_XLSX,
    [t("Lina Remaja Uji"), t(emailAcak("impor-lina")), null, t(remaja.iso), null],
    [t("Mira Dewasa Uji"), t(emailAcak("impor-mira")), null, { tanggal: serialExcel(dewasa.t, dewasa.b, dewasa.h) }, t("KRY-401")],
    [t("Nanda Uji"), null, { angka: 81234567792 }, t("1990-01-01"), null],
    [t("Oki Uji"), t(emailAcak("impor-oki")), null, { angka: 33000 }, null],
    [t("Putri Uji"), t(emailAcak("impor-putri")), null, t("1991-06-01"), { angka: 1234567890123456 }],
  ]);
  await pilihBerkas(halamanA, "karyawan-usia.xlsx", buku);
  await halamanA.getByRole("button", { name: "Periksa berkas" }).click();
  const ringkas = halamanA.getByRole("list", { name: "Ringkasan hasil pemeriksaan" });
  await expect(ringkas.getByRole("listitem")).toHaveText([/Peserta baru\s*1/, /Sudah terdaftar\s*0/, /Perlu diperbaiki\s*4/, /Ganda\s*0/]);
  const tabel = halamanA.getByRole("table", { name: "Hasil pemeriksaan per baris berkas" });
  const baris = (teks: string) => tabel.getByRole("row").filter({ hasText: teks });
  await expect(baris("Peserta di bawah 18 tahun belum dapat diimpor")).toContainText("2");
  await expect(baris("Nomor HP terbaca sebagai angka di Excel")).toContainText("4");
  await expect(baris("Tanggal lahir terbaca sebagai angka di Excel")).toContainText("5");
  await expect(baris("Nomor induk karyawan lebih dari 15 digit")).toContainText("6");
  const isi = (await halamanA.locator("main").textContent()) ?? "";
  for (const mentah of [remaja.iso, "81234567792", "1234567890123456", "33000"]) expect(isi).not.toContain(mentah);
  await fotoDuaUkuran(halamanA, "9-usia-dan-jebakan-excel");

  await halamanA.getByRole("button", { name: "Impor 1 peserta baru" }).click();
  await expect(halamanA.getByRole("heading", { name: "Impor selesai" })).toBeVisible();
  expect(await jumlahPeserta(halamanA)).toBe(sebelum + 1);
  const r = await bff(halamanA, "GET", "/v1/corporate/participants?limit=100");
  const nama = (JSON.parse(r.teks) as { data: { items: { full_name: string }[] } }).data.items.map((x) => x.full_name);
  expect(nama).toContain("Mira Dewasa Uji");
  for (const ditolak of ["Lina Remaja Uji", "Nanda Uji", "Oki Uji", "Putri Uji"]) expect(nama).not.toContain(ditolak);
  // Perusahaan B tidak tersentuh impor A.
  expect(await jumlahPeserta(halamanB)).toBe(1);
});
