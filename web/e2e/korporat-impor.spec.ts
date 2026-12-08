// CR-051 P5: uji ujung ke ujung impor peserta CSV web korporat di peramban sungguhan, dari sisi HR (US-1907 slice 2;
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

const pilihBerkas = (p: Page, nama: string, isi: string | Buffer) =>
  p.getByLabel("Pilih berkas CSV").setInputFiles({ name: nama, mimeType: "text/csv", buffer: typeof isi === "string" ? Buffer.from(isi, "utf8") : isi });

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
  await expect(halamanA.getByLabel("Masukkan ke grup (opsional)").getByRole("option", { name: GRUP_A })).toHaveCount(1);
  await expect(halamanA.getByLabel("Masukkan ke grup (opsional)").getByRole("option", { name: "Grup Perusahaan Lain Uji" })).toHaveCount(0);
  await foto(halamanA, "1-pilih-berkas");
  // Templat diunduh dari browser (Blob), header persis.
  const unduhan = halamanA.waitForEvent("download");
  await halamanA.getByRole("button", { name: "Unduh templat CSV" }).click();
  const d = await unduhan;
  expect(d.suggestedFilename()).toBe("templat-peserta-ruang-sehat.csv");
  // Berkas Excel ditolak di layar tanpa permintaan.
  await pilihBerkas(halamanA, "peserta.xlsx", Buffer.from("PK\u0003\u0004"));
  await expect(halamanA.locator(".rs-field__error")).toContainText("Excel belum didukung");
  await foto(halamanA, "1b-berkas-excel-ditolak");
});

test("IM-2: pratinjau berkas BOM + titik koma: ringkasan, galat per baris tanpa isi sel, NIK dibuang; konfirmasi ke grup (AC1-AC6, AC10, AC12)", async () => {
  const sebelum = await jumlahPeserta(halamanA);
  await pilihBerkas(halamanA, "karyawan-gudang.csv", berkasUtama());
  await halamanA.getByLabel("Masukkan ke grup (opsional)").selectOption(idGrupA);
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
  await halamanA.getByLabel("Masukkan ke grup (opsional)").selectOption(idGrupA);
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
