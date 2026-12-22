// US-1911 (penjadwalan setelah lunas) dan US-1912 (rekap kehadiran HR) ujung ke ujung di peramban sungguhan: invoice
// pesanan perusahaan A dilunasi lewat jalur transfer Keuangan (US-1910, dua orang), Layanan Pelanggan menetapkan lalu
// mengubah jadwal lewat Back Office (KEPUTUSAN-1778, KEPUTUSAN-1799), HR melihat jadwal di zona lokasi (AB-40) di detail
// dan daftar pesanan, Layanan Pelanggan mencatat kehadiran dari laporan klinik (KEPUTUSAN-1788), HR membuka rekap dan
// mengunduh CSV (E-05, E-12, sel rumus dinetralkan), HR perusahaan B mendapat 404 di semua kanal (AC4).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-pelaksanaan.spec.ts` (stack sekali pakai; KEPUTUSAN-816/820),
// bukan oleh vitest atau scripts/verify.sh. Skenario berurutan dan berbagi keadaan, mode serial. Data sintetis: perusahaan
// lewat alur daftar + verifikasi, paket/peserta/invoice lewat fixture SQL superuser (lib/katalog.ts, lib/peserta-pesanan.ts,
// lib/tagihan.ts; pola KEPUTUSAN-970/974/976), pelunasan dan penjadwalan lewat aplikasi (bukan SQL), sehingga semua penjaga
// database jadwal (invoice Lunas, AB-83) dan kehadiran (hari layanan) berlaku. Cuplikan desktop 1440 dan ponsel 390 hanya
// bila `E2E_CUPLIKAN=<direktori lokal>` diisi (lib/cuplikan.ts).
//
// Waktu: kehadiran baru dapat dicatat mulai hari layanan menurut zona jadwal (409 3291), sedangkan jadwal wajib di masa
// depan. Jadwal ditaruh beberapa menit dari sekarang pada hari yang sama di zona klinik (WITA); bila run dimulai kurang
// dari 30 menit sebelum tengah malam WITA, persiapan menunggu sampai lewat tengah malam.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { LABEL_DOKUMEN, aktivasiDariEmail, dataPerusahaan, daftarPerusahaan, jeda, masuk, masukPertama, unggahDokumen, type DataPerusahaan } from "./lib/alur.ts";
import { sqlAudit, tungguRelayAudit } from "./lib/audit.ts";
import { bff, rc } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin, passwordAcak, sql } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn, type PaketUji } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";
import { lunasiLewatTransfer } from "./lib/mutasi.ts";
import { buatGrupPeserta, type GrupUji } from "./lib/peserta-pesanan.ts";
import { invoiceLewatJatuhTempo, type InvoiceLama } from "./lib/tagihan.ts";

test.describe.configure({ mode: "serial" });

const ZONA = "Asia/Makassar";
const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let perusahaanA: DataPerusahaan;
let halamanA: Page;
let halamanB: Page;
let cs: Page;
let keuangan: Page;
/** Dua akun Keuangan (pencatat dan penyetuju, empat mata US-1910) untuk pelunasan di PL-2. */
let pelunas: { pencatat: Page; penyetuju: Page };
let paket: PaketUji;
let grup: GrupUji;
let invoice: InvoiceLama;
let idPesanan = "";
/** ID snapshot peserta (participant_ref) urut nama: [Hadir, Tidak hadir, Belum dicatat]. */
let rujukan: string[] = [];
let mulaiAwal = "";
let mulaiBaru = "";

const NAMA = ["Peserta Pelaksanaan Ani", "Peserta Pelaksanaan Bayu", "Peserta Pelaksanaan Citra"] as const;
/** Nomor induk karyawan Bayu berawalan `-`: wajib dinetralkan di CSV (M-54); karakter sah di skema (`^[A-Za-z0-9._/-]`). */
const NIK_KARYAWAN = ["PLK-001", "-PLK002", null] as const;

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta", acceptDownloads: true });
  konteks.push(k);
  return k.newPage();
}

/** Perusahaan Aktif dengan satu HR yang sudah masuk (persiapan, bukan skenario; alurnya diuji di korporat-cr021). */
async function perusahaanAktif(browser: Browser, verifikator: Page, huruf: string): Promise<{ data: DataPerusahaan; halaman: Page }> {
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
  return { data, halaman: p };
}

/** Tanggal kalender `YYYY-MM-DD` saat `t` di zona klinik. */
function tanggalDiZona(t: Date): string {
  return new Intl.DateTimeFormat("en-CA", { timeZone: ZONA, year: "numeric", month: "2-digit", day: "2-digit" }).format(t);
}

/** Tanggal dan jam yang ditampilkan web korporat (`formatJadwal`, AB-40) untuk `iso` di zona klinik. */
function tampilan(iso: string): { tanggal: string; jam: string } {
  const d = new Date(iso);
  const tanggal = new Intl.DateTimeFormat("id-ID", { timeZone: ZONA, weekday: "long", day: "numeric", month: "long", year: "numeric" }).format(d);
  const jam = new Intl.DateTimeFormat("id-ID", { timeZone: ZONA, hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).format(d).replace(":", ".");
  return { tanggal, jam: `${jam} WITA` };
}

/** Saat mulai `menit` menit dari sekarang, dibulatkan ke menit penuh berikutnya (RFC 3339 UTC). */
function mulaiDalam(menit: number): string {
  const t = new Date(Date.now() + menit * 60_000);
  t.setUTCSeconds(0, 0);
  t.setUTCMinutes(t.getUTCMinutes() + 1);
  return t.toISOString();
}

/** Nilai di bagian "Jadwal pelaksanaan" (detail pesanan juga punya baris "Lokasi" untuk lokasi layanan). */
function nilai(p: Page, label: string) {
  return p.getByRole("region", { name: "Jadwal pelaksanaan" }).locator("dt", { hasText: new RegExp(`^${label}$`) }).locator("xpath=following-sibling::dd[1]");
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(3_000_000);
  // Hindari jadwal yang melewati tengah malam WITA (lihat kepala berkas): tunggu paling lama 31 menit.
  while (tanggalDiZona(new Date()) !== tanggalDiZona(new Date(Date.now() + 30 * 60_000))) await jeda(30_000);
  pasangTarifPpn(1_000);
  paket = buatPaket({ awalan: "Pelaksanaan", hargaRekanan: 10_010, marginBp: 1_000, min: 1, maks: 50, onsite: false });
  // Klinik di zona WITA: jadwal tampil dengan label zona lokasi, bukan WIB peramban (AB-40).
  sql(E2E.dbSuperuser(), "UPDATE app.partner SET time_zone = :'zona' WHERE display_name = :'nama'", { zona: ZONA, nama: paket.namaRekanan });
  const verifikator = await buatAdmin("verifikator-pelaksanaan", ["verifier"]);
  const vp = await konteksBaru(browser);
  await masuk(vp, E2E.backoffice(), verifikator.akun);
  const a = await perusahaanAktif(browser, vp, "J");
  perusahaanA = a.data;
  halamanA = a.halaman;
  const b = await perusahaanAktif(browser, vp, "K");
  halamanB = b.halaman;

  // Pesanan A dengan invoice Terbit (fixture) dan tiga peserta beku (snapshot US-1906 AC2).
  grup = buatGrupPeserta(perusahaanA.nib, perusahaanA.emailHr, "Pelaksanaan E2E", NAMA.length);
  invoice = invoiceLewatJatuhTempo(perusahaanA.nib, perusahaanA.emailHr, paket.namaLayanan, NAMA.length, 0);
  idPesanan = sql(E2E.dbSuperuser(), "SELECT corporate_order_id::text FROM app.b2b_invoice WHERE id = :'id'", { id: invoice.id });
  for (const [i, idPeserta] of grup.peserta.entries()) {
    sql(
      E2E.dbSuperuser(),
      `UPDATE app.corporate_participant SET full_name = :'nama', employee_number = NULLIF(:'nik', '') WHERE id = :'peserta';
       INSERT INTO app.corporate_order_participant
           (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date, employee_number)
         SELECT uuidv7(), :'pesanan'::uuid, p.corporate_client_id, p.id, p.full_name, p.email, p.birth_date, p.employee_number
           FROM app.corporate_participant p WHERE p.id = :'peserta'::uuid;`,
      { nama: NAMA[i] ?? "", nik: NIK_KARYAWAN[i] ?? "", peserta: idPeserta, pesanan: idPesanan },
    );
  }
  rujukan = sql(
    E2E.dbSuperuser(),
    "SELECT id::text FROM app.corporate_order_participant WHERE corporate_order_id = :'pesanan' ORDER BY full_name",
    { pesanan: idPesanan },
  ).split("\n");
  expect(rujukan).toHaveLength(NAMA.length);

  const [csAdmin, k1, k2] = [
    await buatAdmin("cs-pelaksanaan", ["customer_service"]),
    await buatAdmin("keuangan-pelaksanaan-1", ["finance"]),
    await buatAdmin("keuangan-pelaksanaan-2", ["finance"]),
  ];
  cs = await konteksBaru(browser);
  await masuk(cs, E2E.backoffice(), csAdmin.akun);
  keuangan = await konteksBaru(browser, true);
  await masuk(keuangan, E2E.backoffice(), k1.akun);
  const penyetuju = await konteksBaru(browser, true);
  await masuk(penyetuju, E2E.backoffice(), k2.akun);
  pelunas = { pencatat: keuangan, penyetuju };
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("PL-1: jadwal untuk pesanan yang belum lunas ditolak 409 3175 tanpa jadwal; HR melihat 'Menunggu jadwal' dan rekap belum tersedia (US-1911 AC2, AB-83; US-1912 AC1)", async () => {
  mulaiAwal = mulaiDalam(5);
  const r = await bff(cs, "PUT", `/backoffice/v1/corporate-orders/${idPesanan}/schedule`, { starts_at: mulaiAwal });
  expect(r.status).toBe(409);
  expect(rc(r.teks)).toBe(RC.pesananBelumLunas);
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.corporate_order_schedule WHERE corporate_order_id = :'id'", { id: idPesanan })).toBe("0");
  // Keuangan bukan penjadwal (KEPUTUSAN-1778): 403 tanpa efek.
  const k = await bff(keuangan, "PUT", `/backoffice/v1/corporate-orders/${idPesanan}/schedule`, { starts_at: mulaiAwal });
  expect(k.status).toBe(403);

  await halamanA.goto(`${E2E.korporat()}/pesanan`);
  const baris = halamanA.getByRole("row").filter({ hasText: invoice.nomorPesanan });
  await expect(baris).toContainText("Menunggu pembayaran");
  await expect(baris).toContainText("Menunggu jadwal");
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}/kehadiran`);
  await expect(halamanA.getByText("Rekap kehadiran belum tersedia")).toBeVisible();
  await expect(halamanA.getByRole("button", { name: "Unduh CSV" })).toHaveCount(0);
});

test("PL-2: sesudah lunas HR melihat 'Lunas, menunggu jadwal' dengan penjelasan; Layanan Pelanggan menetapkan jadwal; HR melihat tanggal, jam WITA, dan lokasi di detail dan daftar (US-1911 AC1)", async () => {
  await lunasiLewatTransfer(pelunas.pencatat, pelunas.penyetuju, invoice, perusahaanA.namaBadan);
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}`);
  await expect(halamanA.getByText("Lunas, menunggu jadwal").first()).toBeVisible();
  await expect(halamanA.getByText(/Ruang Sehat sedang mengonfirmasi jadwal pelaksanaan dengan/)).toBeVisible();
  await cuplik(halamanA, "pl-01-pesanan-menunggu-jadwal");

  const r = await bff(cs, "PUT", `/backoffice/v1/corporate-orders/${idPesanan}/schedule`, { starts_at: mulaiAwal });
  expect(r.status, r.teks).toBe(200);
  // Pemutaran ulang tidak membuat jadwal kedua (KEPUTUSAN-1809: 3005 tanpa notifikasi ulang).
  const ulang = await bff(cs, "PUT", `/backoffice/v1/corporate-orders/${idPesanan}/schedule`, { starts_at: mulaiAwal });
  expect(ulang.status).toBe(409);
  expect(rc(ulang.teks)).toBe(RC.konflikStatus);

  const t = tampilan(mulaiAwal);
  await halamanA.reload();
  await expect(halamanA.getByText("Terjadwal").first()).toBeVisible();
  const jadwal = halamanA.getByRole("region", { name: "Jadwal pelaksanaan" });
  await expect(nilai(halamanA, "Tanggal")).toHaveText(t.tanggal);
  await expect(nilai(halamanA, "Jam mulai")).toHaveText(t.jam);
  await expect(nilai(halamanA, "Lokasi")).toContainText("Jl. Uji Sintetis No. 2");
  await expect(jadwal.getByText("Jadwal diubah")).toHaveCount(0);
  await cuplik(halamanA, "pl-02-pesanan-terjadwal");

  await halamanA.goto(`${E2E.korporat()}/pesanan`);
  const baris = halamanA.getByRole("row").filter({ hasText: invoice.nomorPesanan });
  await expect(baris).toContainText("Terjadwal");
  await expect(baris).toContainText(t.jam);
});

test("PL-3: Layanan Pelanggan mengubah jadwal; HR melihat jadwal baru dan waktu perubahan tanpa sebab; revisi basi ditolak 3005 (US-1911, KEPUTUSAN-1799)", async () => {
  mulaiBaru = mulaiDalam(8);
  const basi = await bff(cs, "POST", `/backoffice/v1/corporate-orders/${idPesanan}/schedule-changes`, {
    starts_at: mulaiBaru,
    reason_code: "company_request",
    expected_revision: 1,
  });
  expect(basi.status).toBe(409);
  expect(rc(basi.teks)).toBe(RC.konflikStatus);
  const r = await bff(cs, "POST", `/backoffice/v1/corporate-orders/${idPesanan}/schedule-changes`, {
    starts_at: mulaiBaru,
    reason_code: "company_request",
    expected_revision: 0,
  });
  expect(r.status, r.teks).toBe(200);

  const t = tampilan(mulaiBaru);
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}`);
  await expect(nilai(halamanA, "Jam mulai")).toHaveText(t.jam);
  await expect(nilai(halamanA, "Jadwal diubah")).toBeVisible();
  await expect(halamanA.getByText(`menjadi ${t.tanggal}, ${t.jam}`)).toBeVisible();
  // Sebab perubahan tidak pernah tampil bagi HR (KEPUTUSAN-1799).
  await expect(halamanA.getByText(/permintaan perusahaan|company_request|klinik menolak/i)).toHaveCount(0);
  await cuplik(halamanA, "pl-03-jadwal-diubah");
});

test("PL-4: kehadiran dicatat Layanan Pelanggan; HR melihat jumlah dan status per peserta tanpa data hasil, respons no-store (US-1912 AC1, AC2, AC5, AC6)", async () => {
  const r = await bff(cs, "POST", `/backoffice/v1/corporate-orders/${idPesanan}/attendance`, {
    records: [
      { participant_ref: rujukan[0], status: "attended" },
      { participant_ref: rujukan[1], status: "absent" },
    ],
  });
  expect(r.status, r.teks).toBe(200);

  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}/kehadiran`);
  const ubin = halamanA.getByRole("list", { name: "Jumlah peserta per status kehadiran" });
  await expect(ubin.getByRole("listitem").filter({ hasText: /^Hadir/ })).toContainText("1");
  await expect(ubin.getByRole("listitem").filter({ hasText: "Tidak hadir" })).toContainText("1");
  await expect(ubin.getByRole("listitem").filter({ hasText: "Belum dicatat" })).toContainText("1");
  const tabel = halamanA.getByRole("table", { name: "Kehadiran peserta" });
  await expect(tabel.getByRole("row").filter({ hasText: NAMA[0] })).toContainText("Hadir");
  await expect(tabel.getByRole("row").filter({ hasText: NAMA[1] })).toContainText("Tidak hadir");
  await expect(tabel.getByRole("row").filter({ hasText: NAMA[2] })).toContainText("Belum dicatat");
  await cuplik(halamanA, "pl-04-rekap-kehadiran");

  // AC5: tidak ada penanda yang berasal dari hasil; AC6: no-store di BFF.
  const api = await halamanA.evaluate(async (jalur) => {
    // Seperti lib/bff.ts (cookie sesi + token CSRF sesi), tetapi header Cache-Control juga dibaca.
    const sesi = (await (await fetch("/auth/session", { credentials: "same-origin" })).json()) as { data?: { csrf_token?: string } };
    const res = await fetch(jalur, { credentials: "same-origin", headers: { "x-csrf-token": sesi.data?.csrf_token ?? "" } });
    return { status: res.status, cache: res.headers.get("cache-control"), teks: await res.text() };
  }, `/bff/v1/corporate/orders/${idPesanan}/attendance`);
  expect(api.status).toBe(200);
  expect(api.cache ?? "").toContain("no-store");
  const butir = (JSON.parse(api.teks) as { data: { items: Record<string, unknown>[] } }).data.items;
  expect(butir).toHaveLength(NAMA.length);
  for (const b of butir) {
    expect(Object.keys(b).sort()).toEqual(["attendance_recorded_at", "attendance_status", "employee_number", "full_name", "invitation", "participant_id"]);
  }
  // Kunci di semua kedalaman (bukan teks utuh: pesan amplop "Berhasil" memuat "hasil").
  const kunci: string[] = [];
  const kumpulkan = (v: unknown): void => {
    if (Array.isArray(v)) v.forEach(kumpulkan);
    else if (v !== null && typeof v === "object")
      for (const [k, isi] of Object.entries(v)) {
        kunci.push(k);
        kumpulkan(isi);
      }
  };
  kumpulkan(JSON.parse(api.teks));
  expect(kunci.filter((k) => /result|summary|follow_up|hasil|ringkasan/i.test(k))).toEqual([]);
});

test("PL-5: unduh CSV berisi peserta perusahaan sendiri dengan sel rumus dinetralkan; E-05 dan E-12 bertenant A (US-1912 AC3, AC6)", async () => {
  const unduhan = halamanA.waitForEvent("download");
  await halamanA.getByRole("button", { name: "Unduh CSV" }).click();
  const berkas = await unduhan;
  expect(berkas.suggestedFilename()).toMatch(/\.csv$/);
  // Browser jarak jauh: path() tidak tersedia; dibaca lewat aliran (pola korporat-tagihan.spec.ts).
  const potongan: Buffer[] = [];
  for await (const c of await berkas.createReadStream()) potongan.push(Buffer.from(c as Uint8Array));
  const isi = Buffer.concat(potongan).toString("utf8");
  expect(isi.startsWith("\u{FEFF}")).toBe(true);
  expect(isi).toContain("\"Nama\",\"Nomor induk karyawan\",\"Status undangan\",\"Status kehadiran\"");
  expect(isi).toContain(`"${NAMA[0]}","PLK-001"`);
  expect(isi).toContain(`"${NAMA[1]}","'-PLK002"`);
  expect(isi).toContain(`"${NAMA[2]}"`);
  expect(isi.trim().split(/\r?\n/)).toHaveLength(1 + NAMA.length);
  expect(isi).not.toContain("@");

  await tungguRelayAudit();
  const idA = sql(E2E.dbSuperuser(), "SELECT id::text FROM app.corporate_client WHERE nib = :'nib' AND deleted_at IS NULL", { nib: perusahaanA.nib });
  const hitung = (kode: string, aksi: string): number =>
    Number(
      sqlAudit(
        `SELECT count(*) FROM audit.audit_event WHERE event_code = :'kode' AND action_name = :'aksi' AND outcome = 'success'
           AND object_id = :'objek' AND tenant_id = :'tenant'`,
        { kode, aksi, objek: idPesanan, tenant: idA },
      ),
    );
  expect(hitung("e_05", "corporate_attendance_viewed")).toBeGreaterThanOrEqual(1);
  expect(hitung("e_12", "corporate_attendance_exported")).toBe(1);
  // Audit tanpa nama dan nomor induk karyawan peserta.
  const isiAudit = sqlAudit(
    "SELECT coalesce(string_agg(to_jsonb(e)::text, E'\\n'), '') FROM audit.audit_event e WHERE object_id = :'objek'",
    { objek: idPesanan },
  );
  for (const s of [...NAMA, "PLK-001", "-PLK002"]) expect(isiAudit.includes(s), `${s} muncul di audit`).toBe(false);
});

test("PL-6: HR perusahaan lain mendapat 'Data tidak ditemukan' dan 404 untuk detail, rekap, dan ekspor, sama dengan ID acak (US-1912 AC4, US-1904 AC3)", async () => {
  for (const jalur of [`/v1/corporate/orders/${idPesanan}`, `/v1/corporate/orders/${idPesanan}/attendance`, `/v1/corporate/orders/${idPesanan}/attendance-export`]) {
    const r = await bff(halamanB, "GET", jalur);
    expect(r.status, jalur).toBe(404);
    expect(r.teks).not.toContain(NAMA[0]);
  }
  const acak = await bff(halamanB, "GET", "/v1/corporate/orders/00000000-0000-7000-8000-000000000000/attendance");
  expect(acak.status).toBe(404);
  await halamanB.goto(`${E2E.korporat()}/pesanan/${idPesanan}/kehadiran`);
  await expect(halamanB.getByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeVisible();
  await expect(halamanB.getByText(NAMA[0])).toHaveCount(0);
  await halamanB.goto(`${E2E.korporat()}/pesanan`);
  await expect(halamanB.getByText(invoice.nomorPesanan)).toHaveCount(0);
});

test("PL-7: HR mencari pesanan dengan sebagian nomor; nomor yang tidak ada menampilkan pesan kosong; nomor A dicari HR B = daftar kosong (TD-910)", async () => {
  await halamanA.goto(`${E2E.korporat()}/pesanan`);
  const kotak = halamanA.getByRole("searchbox", { name: "Cari nomor pesanan" });
  await kotak.fill("PK-000000-000000");
  await kotak.press("Enter");
  await expect(halamanA.getByRole("heading", { name: "Tidak ada pesanan dengan nomor itu" })).toBeVisible();
  await cuplik(halamanA, "pl-07-cari-tidak-ada");
  await kotak.fill(invoice.nomorPesanan.slice(-6).toLowerCase());
  await kotak.press("Enter");
  await expect(halamanA.getByRole("row").filter({ hasText: invoice.nomorPesanan })).toBeVisible();
  await cuplik(halamanA, "pl-07-cari-ketemu");
  // Isolasi: HR B tidak pernah menerima pesanan A lewat pencarian (jawaban sama dengan nomor yang tidak ada).
  const r = await bff(halamanB, "GET", `/v1/corporate/orders?q=${invoice.nomorPesanan}`);
  expect(r.status).toBe(200);
  expect((JSON.parse(r.teks) as { data: { items: unknown[] } }).data.items).toEqual([]);
  expect(r.teks).not.toContain(idPesanan);
  const salah = await bff(halamanA, "GET", "/v1/corporate/orders?q=PK%25");
  expect(salah.status).toBe(422);
  expect(rc(salah.teks)).toBe(RC.dataTidakValid);
});
