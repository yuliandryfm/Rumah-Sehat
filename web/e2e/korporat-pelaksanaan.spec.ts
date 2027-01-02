// Gerbang persetujuan berbagi (AB-87, temuan keamanan B-1): di PL-8 hanya Ani yang identitasnya disetujui Verifikator
// (nama dan tanggal lahir sama dengan snapshot) yang dapat memberi persetujuan; Bayu (tertaut, belum terverifikasi) 404 3001.
// US-1914 (ringkasan hasil untuk HR dengan persetujuan, PL-8..PL-10) memakai pesanan dan peserta yang sama di akhir berkas:
// kesimpulan hanya untuk peserta Hadir (KEPUTUSAN-2813), peserta yang dihapus tanpa nama di semua layar HR: ringkasan
// hasil (PL-11), rekap kehadiran dan tab Peserta pesanan beserta ekspor CSV (PL-12, TD-2081) (KEPUTUSAN-3106).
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
import { LABEL_DOKUMEN, aktivasiDariEmail, dataPerusahaan, daftarPerusahaan, jeda, masuk, masukPertama, pngSintetis, unggahDokumen, type DataPerusahaan } from "./lib/alur.ts";
import { sqlAudit, tungguRelayAudit } from "./lib/audit.ts";
import { bff, rc } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin, passwordAcak, sql, uuidv7 } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn, type PaketUji } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";
import { ajukanIdentitas, apiPasien, nikSintetis, pasienAktif, penerimaPemilik, type PasienAktif } from "./lib/pasien.ts";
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
      // Tanggal lahir = tanggal lahir pendaftaran pasien sintetis (lib/pasien.ts), supaya identitas Ani yang disetujui di
      // PL-8 cocok dengan snapshot (gerbang persetujuan berbagi AB-87, temuan keamanan B-1).
      `UPDATE app.corporate_participant SET full_name = :'nama', employee_number = NULLIF(:'nik', ''), birth_date = DATE '1990-05-17'
         WHERE id = :'peserta';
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
    expect(Object.keys(b).sort()).toEqual(["attendance_recorded_at", "attendance_status", "employee_number", "full_name", "invitation", "participant_id", "registered"]);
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

test("PL-5b: Layanan Pelanggan mencentang 'Identitas dicocokkan' di layar Back Office; Hadir tanpa centang tersimpan belum dicocokkan; centang untuk peserta Tidak hadir ditolak 422 tanpa efek (TD-2700, US-1915 AC4, PT-66, KEPUTUSAN-3822)", async () => {
  /** Konfirmasi identitas pada catatan kehadiran berlaku (tanpa pengganti) untuk snapshot peserta `ref`. */
  const identitasBerlaku = (ref: string): string =>
    sql(
      E2E.dbSuperuser(),
      `SELECT a.identity_confirmed::text FROM app.corporate_order_attendance a
         JOIN app.corporate_order_participant p
           ON p.corporate_order_id = a.corporate_order_id AND p.corporate_participant_id = a.corporate_participant_id
        WHERE p.id = :'ref'::uuid AND NOT EXISTS (SELECT 1 FROM app.corporate_order_attendance b WHERE b.previous_id = a.id)`,
      { ref },
    );
  const jumlahCatatan = (): string =>
    sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.corporate_order_attendance WHERE corporate_order_id = :'id'::uuid", { id: idPesanan });
  const [ani, bayu, citra] = [rujukan[0] ?? "", rujukan[1] ?? "", rujukan[2] ?? ""];

  // Negatif (tanpa centang): PL-4 mencatat Ani Hadir tanpa identity_confirmed; tersimpan sebagai belum dicocokkan.
  expect(identitasBerlaku(ani)).toBe("false");
  await cs.setViewportSize({ width: 1440, height: 900 });
  await cs.goto(`${E2E.backoffice()}/pesanan-korporat/${idPesanan}`);
  const tabel = cs.getByRole("table", { name: "Kehadiran peserta" });
  const baris = (i: 0 | 1 | 2) => tabel.getByRole("row").filter({ hasText: NAMA[i] });
  await expect(baris(0)).toContainText("Identitas belum dicocokkan");
  const centangAni = cs.getByRole("checkbox", { name: `Identitas dicocokkan: ${NAMA[0]}` });
  await expect(centangAni).not.toBeChecked();
  // Kotak hanya untuk pilihan Hadir: Bayu (Tidak hadir) dan Citra (belum dicatat) tanpa kotak.
  for (const i of [1, 2] as const) await expect(cs.getByRole("checkbox", { name: `Identitas dicocokkan: ${NAMA[i]}` })).toHaveCount(0);

  // Negatif server: centang untuk peserta Tidak hadir ditolak per isian, seluruh permintaan tanpa efek.
  const sebelum = jumlahCatatan();
  const tolak = await bff(cs, "POST", `/backoffice/v1/corporate-orders/${idPesanan}/attendance`, {
    records: [{ participant_ref: bayu, status: "absent", identity_confirmed: true }],
  });
  expect(tolak.status, tolak.teks).toBe(422);
  expect(rc(tolak.teks)).toBe(RC.dataTidakValid);
  const galatIsian = (JSON.parse(tolak.teks) as { metadata: { errors: { field: string; code: string }[] } }).metadata.errors;
  expect(galatIsian.map((e) => `${e.field}:${e.code}`)).toEqual(["records[0].identity_confirmed:requires_attended"]);
  expect(jumlahCatatan()).toBe(sebelum);

  // Negatif layar: mencentang lalu melepasnya bukan perubahan.
  await centangAni.check();
  await expect(cs.getByRole("button", { name: "Simpan kehadiran (1)" })).toBeEnabled();
  await centangAni.uncheck();
  await expect(cs.getByRole("button", { name: "Simpan kehadiran", exact: true })).toBeDisabled();

  // Positif: centang eksplisit lalu simpan; catatan pengganti berlaku dengan identitas dicocokkan, status tetap Hadir.
  await centangAni.check();
  await cuplik(cs, "pl-05b-kehadiran-identitas-dicentang");
  // Ponsel 390: tanpa gulir samping; kotak centang di dalam layar dan setinggi sentuh.
  await cs.setViewportSize({ width: 390, height: 844 });
  await jeda(200);
  expect(await cs.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  const kotak = await baris(0).locator(".bo-centang-identitas .rs-check__row").boundingBox();
  expect((kotak?.x ?? -1) >= 0 && (kotak?.x ?? 0) + (kotak?.width ?? 999) <= 390.5, "centang di dalam layar").toBe(true);
  expect(kotak?.height ?? 0).toBeGreaterThanOrEqual(44);
  await cs.setViewportSize({ width: 1440, height: 900 });
  await cs.getByRole("button", { name: "Simpan kehadiran (1)" }).click();
  const info = cs.getByText(/Kehadiran 1 peserta tersimpan\./);
  await expect(info).toBeVisible();
  await expect(info).not.toContainText("belum ditandai");
  await expect(baris(0)).toContainText("Identitas dicocokkan");
  await expect(baris(0)).not.toContainText("Identitas belum dicocokkan");
  await expect(centangAni).toBeChecked();
  expect(identitasBerlaku(ani)).toBe("true");
  expect(identitasBerlaku(bayu)).toBe("false");
  expect(identitasBerlaku(citra)).toBe("");
  await cuplik(cs, "pl-05b-kehadiran-identitas-tersimpan");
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

/** Pasien aplikasi mobile yang menautkan peserta `i` (tertaut = jawaban undangan `accepted`, seperti penautan US-1908). */
const pasien = new Map<number, PasienAktif>();

/**
 * Penautan peserta `i` ke akun pasien `p` lewat fixture SQL superuser: undangan Menunggu dikirim lalu diterima dengan
 * jawaban bertaut ke penerima layanan, persis baris yang ditulis alur terima undangan (`corporate/invitation`). Alur
 * terima undangan lewat email diuji di korporat-undangan.spec.ts; di sini yang diuji hanya pembacaan ringkasan.
 */
function tautkan(i: number, p: PasienAktif, penerima: string): void {
  sql(
    E2E.dbSuperuser(),
    `BEGIN;
     INSERT INTO app.corporate_invitation (id, corporate_client_id, corporate_order_id, corporate_participant_id, expires_at)
       SELECT :'inv'::uuid, corporate_client_id, corporate_order_id, corporate_participant_id, now() + interval '3 days'
         FROM app.corporate_order_participant WHERE corporate_order_id = :'pesanan'::uuid AND corporate_participant_id = :'peserta'::uuid;
     INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, to_status, actor_type, correlation_id)
       VALUES (:'ev1'::uuid, :'inv'::uuid, 1, 'queued', 'system', :'kor1'::uuid);
     INSERT INTO app.corporate_invitation_state (corporate_invitation_id, status, version, corporate_client_id, corporate_order_id, corporate_participant_id)
       SELECT id, 'queued', 1, corporate_client_id, corporate_order_id, corporate_participant_id FROM app.corporate_invitation WHERE id = :'inv'::uuid;
     INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES (:'ev2'::uuid, :'inv'::uuid, 2, 'queued', 'accepted', 'patient', :'akun'::uuid, :'kor2'::uuid);
     UPDATE app.corporate_invitation_state SET status = 'accepted', version = 2, updated_at = now() WHERE corporate_invitation_id = :'inv'::uuid;
     INSERT INTO app.corporate_invitation_response (id, corporate_invitation_id, corporate_client_id, decision, account_id, care_recipient_id)
       SELECT :'resp'::uuid, id, corporate_client_id, 'accepted', :'akun'::uuid, :'penerima'::uuid FROM app.corporate_invitation WHERE id = :'inv'::uuid;
     COMMIT;`,
    {
      inv: uuidv7(),
      ev1: uuidv7(),
      ev2: uuidv7(),
      kor1: uuidv7(),
      kor2: uuidv7(),
      resp: uuidv7(),
      pesanan: idPesanan,
      peserta: grup.peserta[i] ?? "",
      akun: p.accountId,
      penerima,
    },
  );
}

/** Peserta memberi atau menarik persetujuan berbagi di "aplikasi pasien" (API pasien, US-1913). */
async function putuskan(i: number, keputusan: "granted" | "withdrawn"): Promise<void> {
  const r = await kirimKeputusan(i, keputusan);
  expect(r.status, r.teks).toBe(200);
}

/** Keputusan persetujuan berbagi peserta `i` tanpa memeriksa jawaban (untuk skenario negatif). */
async function kirimKeputusan(i: number, keputusan: "granted" | "withdrawn"): Promise<{ status: number; teks: string }> {
  const akses = pasien.get(i)?.token.access ?? "";
  const jalur = `/patient/v1/corporate-services/${idPesanan}/result-sharing-consent`;
  const teks = JSON.parse((await apiPasien("GET", jalur, akses)).teks) as { data: { text: { consent_text_version_id: string } } };
  return apiPasien("PUT", jalur, akses, { consent_text_version_id: teks.data.text.consent_text_version_id, decision: keputusan });
}

/** Keadaan persetujuan berbagi peserta `i` di "aplikasi pasien" (GET API pasien, US-1913; status TD-2872). */
async function keadaanPersetujuan(i: number): Promise<{ identity_status: string; sharing: boolean }> {
  const akses = pasien.get(i)?.token.access ?? "";
  const r = await apiPasien("GET", `/patient/v1/corporate-services/${idPesanan}/result-sharing-consent`, akses);
  expect(r.status, r.teks).toBe(200);
  return (JSON.parse(r.teks) as { data: { identity_status: string; sharing: boolean } }).data;
}

/**
 * Identitas pemilik akun peserta `i` disetujui lewat jalur sungguhan (US-106 pengajuan NIK + foto, US-201 Verifikator
 * ber-NIK staf menyetujui lewat Back Office). Nama dan tanggal lahir pendaftaran sama dengan snapshot peserta, jadi akun
 * ini lolos gerbang persetujuan berbagi (AB-87, temuan keamanan B-1). NIK dan foto sintetis.
 */
async function setujuiIdentitas(browser: Browser, i: number, penerima: string): Promise<void> {
  const su = await buatAdmin("super-pelaksanaan", ["super_admin"]);
  const pSuper = await konteksBaru(browser);
  await masuk(pSuper, E2E.backoffice(), su.akun);
  const ver = await buatAdmin("verifikator-identitas-pelaksanaan", ["content"]);
  const atur = await bff(pSuper, "PUT", `/backoffice/v1/admin-accounts/${ver.accountId}/sub-roles`, { sub_roles: ["verifier"], staff_nik: nikSintetis() });
  expect(atur.status, atur.teks).toBe(200);
  const pVer = await konteksBaru(browser);
  await masuk(pVer, E2E.backoffice(), ver.akun);
  const permintaan = await ajukanIdentitas(pasien.get(i)?.token.access ?? "", penerima, nikSintetis(), pngSintetis(41 + i));
  const r = await bff(pVer, "POST", `/backoffice/v1/identity-verifications/${permintaan}/approve`);
  expect(r.status, r.teks).toBe(200);
}

/** Baris tabel "Ringkasan hasil peserta" HR perusahaan A untuk peserta `i`. */
function barisHasil(i: number) {
  return halamanA.getByRole("table", { name: "Ringkasan hasil peserta" }).getByRole("row").filter({ hasText: NAMA[i] ?? "" });
}

test("PL-8: Layanan Pelanggan mencatat kesimpulan; HR hanya melihat kesimpulan peserta yang menyetujui, yang lain seragam 'Ringkasan tidak tersedia' (US-1914 AC1, AC2, AC4, AC7)", async ({ browser }) => {
  test.setTimeout(900_000);
  // Ani menyetujui berbagi; Bayu tertaut tetapi tidak pernah memberi persetujuan; Citra tidak punya akun aplikasi.
  const penerima: string[] = [];
  for (const [i, awalan] of [[0, "hasil-ani"], [1, "hasil-bayu"]] as const) {
    const p = await pasienAktif(await konteksBaru(browser), awalan, NAMA[i]);
    pasien.set(i, p);
    const idPenerima = await penerimaPemilik(p.token.access, NAMA[i]);
    penerima[i] = idPenerima;
    tautkan(i, p, idPenerima);
  }
  // Gerbang AB-87 (temuan keamanan B-1, negatif): Bayu tertaut tetapi identitasnya belum disetujui, jadi tidak dapat
  // memberi persetujuan; jawabannya 404 3001 seragam (sama dengan pesanan yang tidak ditautkan) dan tidak ada bukti.
  const tolakBayu = await kirimKeputusan(1, "granted");
  expect(tolakBayu.status, tolakBayu.teks).toBe(404);
  expect(rc(tolakBayu.teks)).toBe(RC.tidakDitemukan);
  // TD-2872: aplikasi diberi tahu bahwa verifikasi identitas diperlukan (tanpa alasan cocok/tidak), tidak berbagi.
  expect(await keadaanPersetujuan(1)).toMatchObject({ identity_status: "identity_verification_required", sharing: false });
  // Positif: identitas Ani disetujui Verifikator (nama dan tanggal lahir sama dengan snapshot), lalu Ani memberi persetujuan.
  await setujuiIdentitas(browser, 0, penerima[0] ?? "");
  expect(await keadaanPersetujuan(0)).toMatchObject({ identity_status: "ready", sharing: false });
  await putuskan(0, "granted");
  expect(await keadaanPersetujuan(0)).toMatchObject({ identity_status: "ready", sharing: true });
  expect(
    sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.corporate_share_consent_record WHERE corporate_order_id = :'pesanan'", { pesanan: idPesanan }),
  ).toBe("1");

  // KEPUTUSAN-2813 (negatif): Bayu Tidak hadir dan Citra belum dicatat (PL-4) menolak SELURUH permintaan, 422 per catatan.
  const jalurCatat = `/backoffice/v1/corporate-orders/${idPesanan}/result-summaries`;
  const tolak = await bff(cs, "POST", jalurCatat, {
    records: [
      { participant_ref: rujukan[0], conclusion: "fit_with_notes" },
      { participant_ref: rujukan[1], conclusion: "temporarily_unfit" },
      { participant_ref: rujukan[2], conclusion: "fit" },
    ],
  });
  expect(tolak.status, tolak.teks).toBe(422);
  expect(rc(tolak.teks)).toBe(RC.dataTidakValid);
  const galatIsian = (JSON.parse(tolak.teks) as { metadata: { errors: { field: string; code: string }[] } }).metadata.errors;
  expect(galatIsian.map((e) => `${e.field}:${e.code}`).sort()).toEqual(["records[1].participant_ref:not_attended", "records[2].participant_ref:not_attended"]);
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.corporate_result_summary WHERE corporate_order_id = :'pesanan'", { pesanan: idPesanan })).toBe("0");

  // Citra dinyatakan Hadir dari laporan klinik; Layanan Pelanggan mencatat kesimpulan Ani dan Citra (hari layanan sudah tiba).
  const hadirCitra = await bff(cs, "POST", `/backoffice/v1/corporate-orders/${idPesanan}/attendance`, {
    records: [{ participant_ref: rujukan[2], status: "attended" }],
  });
  expect(hadirCitra.status, hadirCitra.teks).toBe(200);
  const catat = await bff(cs, "POST", jalurCatat, {
    records: [
      { participant_ref: rujukan[0], conclusion: "fit_with_notes" },
      { participant_ref: rujukan[2], conclusion: "fit" },
    ],
  });
  expect(catat.status, catat.teks).toBe(200);
  expect(JSON.parse(catat.teks)).toMatchObject({ data: { recorded_count: 2 } });
  // AC4: Back Office hanya menulis; respons tanpa nilai dan tidak ada jalur baca.
  expect(catat.teks).not.toMatch(/fit|unfit/);
  const baca = await bff(cs, "GET", `/backoffice/v1/corporate-orders/${idPesanan}/result-summaries`);
  expect([404, 405]).toContain(baca.status);
  expect(baca.teks).not.toMatch(/fit|unfit/);

  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}`);
  await halamanA.getByRole("navigation", { name: "Bagian pesanan" }).getByRole("link", { name: "Ringkasan hasil" }).click();
  await expect(halamanA).toHaveURL(new RegExp(`/pesanan/${idPesanan}/ringkasan-hasil$`));
  await expect(halamanA.getByRole("table", { name: "Ringkasan hasil peserta" })).toBeVisible();
  await expect(barisHasil(0)).toContainText("Fit dengan catatan");
  await expect(barisHasil(0)).toContainText("Dibagikan atas persetujuan peserta");
  // AC2: Bayu (tertaut, tanpa kesimpulan karena Tidak hadir) dan Citra (kesimpulan ada, tanpa akun) tampil persis sama.
  for (const i of [1, 2]) {
    await expect(barisHasil(i)).toContainText("Ringkasan tidak tersedia");
    await expect(barisHasil(i)).not.toContainText(/Fit|Tidak fit/);
  }
  await expect(halamanA.getByText("Tidak fit sementara")).toHaveCount(0);
  // AC3, AC7: tanpa hasil lengkap, jumlah, persentase, grafik, atau kontrol persetujuan di layar HR.
  await expect(halamanA.getByRole("main")).not.toContainText(/PDF|persen|%|diagnosis/i);
  await expect(halamanA.getByRole("button", { name: /setuju|tarik persetujuan/i })).toHaveCount(0);
  await cuplik(halamanA, "rh-01-ringkasan-hasil");

  // TD-1527 (AC2): nama peserta yang kesimpulannya terbuka menuju detail; yang tidak terbuka tidak ditautkan.
  await expect(barisHasil(1).getByRole("link")).toHaveCount(0);
  await expect(barisHasil(2).getByRole("link")).toHaveCount(0);
  await barisHasil(0).getByRole("link", { name: NAMA[0] }).click();
  await expect(halamanA).toHaveURL(new RegExp(`/pesanan/${idPesanan}/ringkasan-hasil/${grup.peserta[0] ?? ""}$`));
  await expect(halamanA.getByRole("heading", { level: 1, name: NAMA[0] })).toBeVisible();
  await expect(halamanA.getByText("Fit dengan catatan")).toBeVisible();
  await expect(halamanA.getByText("Dibagikan atas persetujuan peserta")).toBeVisible();
  // KR-39: teks netral, tanpa badge, ikon, atau warna penilaian; tanpa hasil lengkap atau kontrol persetujuan.
  await expect(halamanA.getByRole("main").locator(".rs-badge, svg")).toHaveCount(0);
  await expect(halamanA.getByRole("main")).not.toContainText(/PDF|persen|%|diagnosis/i);
  await cuplik(halamanA, "rh-01b-detail-peserta");

  // ADR-028 butir 3: respons BFF no-store, tanpa kunci selain kolom yang diizinkan, tanpa agregat.
  const api = await halamanA.evaluate(async (jalur) => {
    const sesi = (await (await fetch("/auth/session", { credentials: "same-origin" })).json()) as { data?: { csrf_token?: string } };
    const res = await fetch(jalur, { credentials: "same-origin", headers: { "x-csrf-token": sesi.data?.csrf_token ?? "" } });
    return { status: res.status, cache: res.headers.get("cache-control"), teks: await res.text() };
  }, `/bff/v1/corporate/orders/${idPesanan}/result-summaries`);
  expect(api.status).toBe(200);
  expect(api.cache ?? "").toContain("no-store");
  const data = (JSON.parse(api.teks) as { data: { items: Record<string, unknown>[] } }).data;
  expect(Object.keys(data).sort()).toEqual(["has_more", "items", "next_cursor"]);
  expect(data.items).toHaveLength(NAMA.length);
  for (const b of data.items) expect(Object.keys(b).sort()).toEqual(["conclusion", "employee_number", "full_name", "participant_id", "registered"]);
  expect(data.items.filter((b) => b["conclusion"] !== null)).toHaveLength(1);
});

test("PL-8b: Layanan Pelanggan mencatat ringkasan lewat layar Back Office: hanya peserta Hadir yang dapat dipilih, tinjau, catat; kesimpulan tidak tampil lagi dan HR tetap hanya melihat yang menyetujui (TD-1521, TD-1522; US-1914 AC1, AC2, AC4; KEPUTUSAN-2813)", async () => {
  await cs.goto(`${E2E.backoffice()}/pesanan-korporat/${idPesanan}`);
  const panel = cs.getByRole("region", { name: "Ringkasan hasil peserta" });
  await expect(panel.getByRole("table", { name: "Ringkasan hasil peserta" })).toBeVisible();
  // KEPUTUSAN-2813: Bayu (Tidak hadir) tidak mendapat pilihan; sebabnya tertulis di barisnya.
  await expect(panel.getByRole("combobox", { name: `Kesimpulan ${NAMA[1]}` })).toHaveCount(0);
  await expect(panel.getByRole("row").filter({ hasText: NAMA[1] })).toContainText("Tidak hadir");
  await expect(panel.getByText(/Kesimpulan hanya dapat dicatat untuk peserta yang tercatat Hadir/)).toBeVisible();
  // Nilai yang sama dengan PL-8 (API), jadi PL-9 dan PL-10 tidak berubah; pencatatan ulang menggantikan yang berlaku.
  const pilihan = [
    ["Fit dengan catatan", 0],
    ["Fit", 2],
  ] as const;
  for (const [opsi, i] of pilihan) {
    await panel.getByRole("combobox", { name: `Kesimpulan ${NAMA[i]}` }).click();
    await cs.getByRole("option", { name: opsi, exact: true }).click();
  }
  await panel.getByRole("button", { name: "Tinjau ringkasan (2)" }).click();
  const konfirmasi = panel.getByRole("group", { name: "Catat ringkasan hasil ini?" });
  await expect(konfirmasi).toContainText("Kesimpulan untuk 2 peserta: Fit 1 · Fit dengan catatan 1");
  await cuplik(cs, "pl-08b-ringkasan-hasil-backoffice-tinjau");
  await konfirmasi.getByRole("button", { name: "Catat ringkasan" }).click();
  await expect(panel.getByText("Ringkasan 2 peserta tersimpan.")).toBeVisible();
  // AC4: sesudah simpan tidak ada kesimpulan yang tampil di Back Office; semua pilihan kembali kosong.
  await expect(panel.getByRole("group", { name: "Catat ringkasan hasil ini?" })).toHaveCount(0);
  for (const [, i] of pilihan) await expect(panel.getByRole("combobox", { name: `Kesimpulan ${NAMA[i]}` })).toContainText("Belum dipilih");
  await expect(panel.getByText(/Fit dengan catatan|Tidak fit sementara/)).toHaveCount(0);
  await cuplik(cs, "pl-08b-ringkasan-hasil-backoffice-tersimpan");

  // HR: hasil sama dengan PL-8 (hanya Ani yang menyetujui).
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}/ringkasan-hasil`);
  await expect(barisHasil(0)).toContainText("Fit dengan catatan");
  for (const i of [1, 2]) await expect(barisHasil(i)).toContainText("Ringkasan tidak tersedia");
});

test("PL-9: unduh CSV lewat dialog; hanya peserta yang menyetujui berisi kesimpulan; E-05 dan E-12 bertenant A tanpa nilai kesimpulan (US-1914 AC5, ADR-009)", async () => {
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}/ringkasan-hasil`);
  await halamanA.getByRole("button", { name: "Unduh CSV" }).click();
  const dialog = halamanA.getByRole("dialog", { name: "Unduh ringkasan hasil?" });
  await expect(dialog).toContainText("Ringkasan yang sudah Anda unduh tidak ikut terhapus bila peserta menarik persetujuan.");
  await cuplik(halamanA, "rh-02-dialog-unduh");
  const unduhan = halamanA.waitForEvent("download");
  await dialog.getByRole("button", { name: "Unduh CSV" }).click();
  const berkas = await unduhan;
  expect(berkas.suggestedFilename()).toMatch(/^ringkasan-.*\.csv$/);
  const potongan: Buffer[] = [];
  for await (const c of await berkas.createReadStream()) potongan.push(Buffer.from(c as Uint8Array));
  const isi = Buffer.concat(potongan).toString("utf8");
  expect(isi.startsWith("\u{FEFF}")).toBe(true);
  expect(isi).toContain('"Nama","Nomor induk karyawan","Ringkasan"');
  expect(isi).toContain(`"${NAMA[0]}","PLK-001","Fit dengan catatan"`);
  expect(isi).toContain(`"${NAMA[1]}","'-PLK002","Ringkasan tidak tersedia"`);
  expect(isi).toContain(`"${NAMA[2]}","","Ringkasan tidak tersedia"`);
  expect(isi).not.toMatch(/Tidak fit|"Fit"/);
  expect(isi.trim().split(/\r?\n/)).toHaveLength(1 + NAMA.length);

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
  // Dua pencatatan: lewat API (PL-8) dan lewat layar Back Office (PL-8b).
  expect(hitung("e_09", "corporate_result_summary_recorded")).toBe(2);
  expect(hitung("e_05", "corporate_result_summary_viewed")).toBeGreaterThanOrEqual(1);
  expect(hitung("e_12", "corporate_result_summary_exported")).toBe(1);
  // Audit tanpa nama, nomor induk, dan nilai kesimpulan.
  const isiAudit = sqlAudit(
    "SELECT coalesce(string_agg(to_jsonb(e)::text, E'\\n'), '') FROM audit.audit_event e WHERE object_id = :'objek'",
    { objek: idPesanan },
  );
  for (const sembarang of [...NAMA, "PLK-001", "-PLK002", "fit_with_notes", "temporarily_unfit", "Fit dengan catatan"])
    expect(isiAudit.includes(sembarang), `${sembarang} muncul di audit`).toBe(false);
});

test("PL-10: peserta menarik persetujuan; muat ulang dan endpoint langsung tidak membuka apa pun; detail yang ditolak tercatat gagal; HR perusahaan lain 404 (US-1914 AC2, AC8)", async () => {
  await putuskan(0, "withdrawn");
  await halamanA.reload();
  await expect(halamanA.getByRole("table", { name: "Ringkasan hasil peserta" })).toBeVisible();
  await expect(halamanA.getByText("Fit dengan catatan")).toHaveCount(0);
  for (const i of [0, 1, 2]) await expect(barisHasil(i)).toContainText("Ringkasan tidak tersedia");
  await cuplik(halamanA, "rh-03-persetujuan-ditarik");
  // TD-1527: URL detail yang sama sesudah penarikan menjawab seragam (persetujuan dicek server saat membuka).
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}/ringkasan-hasil/${grup.peserta[0] ?? ""}`);
  await expect(halamanA.getByRole("heading", { level: 1, name: NAMA[0] })).toBeVisible();
  await expect(halamanA.getByText("Ringkasan tidak tersedia").first()).toBeVisible();
  await expect(halamanA.getByText("Fit dengan catatan")).toHaveCount(0);

  // Endpoint langsung: jawaban seragam tanpa kesimpulan, percobaannya tercatat E-05 gagal (tanpa nilai).
  const idPeserta = grup.peserta[0] ?? "";
  const r = await bff(halamanA, "GET", `/v1/corporate/orders/${idPesanan}/result-summaries/${idPeserta}`);
  expect(r.status, r.teks).toBe(200);
  expect(JSON.parse(r.teks)).toMatchObject({ data: { conclusion: null } });
  await tungguRelayAudit();
  const gagal = Number(
    sqlAudit(
      `SELECT count(*) FROM audit.audit_event WHERE event_code = 'e_05' AND action_name = 'corporate_result_summary_viewed'
         AND outcome = 'failure' AND object_id = :'objek'`,
      { objek: idPesanan },
    ),
  );
  expect(gagal).toBeGreaterThanOrEqual(1);

  // HR perusahaan lain: 404 untuk semua kanal, halaman "Data tidak ditemukan", tanpa nama peserta A.
  for (const jalur of [
    `/v1/corporate/orders/${idPesanan}/result-summaries`,
    `/v1/corporate/orders/${idPesanan}/result-summaries/${idPeserta}`,
    `/v1/corporate/orders/${idPesanan}/result-summary-export`,
  ]) {
    const b = await bff(halamanB, "GET", jalur);
    expect(b.status, jalur).toBe(404);
    expect(b.teks).not.toContain(NAMA[0]);
  }
  await halamanB.goto(`${E2E.korporat()}/pesanan/${idPesanan}/ringkasan-hasil`);
  await expect(halamanB.getByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeVisible();
  await expect(halamanB.getByText(NAMA[0])).toHaveCount(0);
  // TD-1527: halaman detail peserta A di sesi HR perusahaan B juga "Data tidak ditemukan".
  await halamanB.goto(`${E2E.korporat()}/pesanan/${idPesanan}/ringkasan-hasil/${idPeserta}`);
  await expect(halamanB.getByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeVisible();
  await expect(halamanB.getByText(NAMA[0])).toHaveCount(0);
});

test("PL-11: peserta yang datanya dihapus tampil 'Peserta tidak lagi terdaftar' tanpa nama, nomor induk, atau tautan di daftar, detail, dan CSV; HR perusahaan lain tetap 404 (TD-1908, KEPUTUSAN-3106)", async () => {
  // Penanda hapus pada baris snapshot pesanan Citra (yang diisi pekerja privasi, TD-1840; di sini lewat fixture SQL superuser).
  sql(
    E2E.dbSuperuser(),
    "UPDATE app.corporate_order_participant SET deleted_at = now(), delete_reason = 'Uji E2E peserta dihapus' WHERE id = :'ref'::uuid",
    { ref: rujukan[2] ?? "" },
  );
  const idCitra = grup.peserta[2] ?? "";
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}/ringkasan-hasil`);
  const tabel = halamanA.getByRole("table", { name: "Ringkasan hasil peserta" });
  await expect(tabel).toBeVisible();
  const baris = tabel.getByRole("row").filter({ hasText: "Peserta tidak lagi terdaftar" });
  await expect(baris).toHaveCount(1);
  await expect(baris).toContainText("Ringkasan tidak tersedia");
  await expect(baris.getByRole("link")).toHaveCount(0);
  await expect(tabel.getByText(NAMA[2])).toHaveCount(0);
  await expect(barisHasil(0)).toBeVisible();
  await cuplik(halamanA, "rh-04-peserta-tidak-terdaftar");

  // API dan detail: tanpa nama dan nomor induk.
  const daftar = await bff(halamanA, "GET", `/v1/corporate/orders/${idPesanan}/result-summaries`);
  expect(daftar.status, daftar.teks).toBe(200);
  expect(daftar.teks).not.toContain(NAMA[2]);
  const butir = (JSON.parse(daftar.teks) as { data: { items: Record<string, unknown>[] } }).data.items.find((b) => b["participant_id"] === idCitra);
  expect(butir).toEqual({ participant_id: idCitra, full_name: null, employee_number: null, conclusion: null, registered: false });
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}/ringkasan-hasil/${idCitra}`);
  await expect(halamanA.getByRole("heading", { level: 1, name: "Peserta tidak lagi terdaftar" })).toBeVisible();
  await expect(halamanA.getByText(NAMA[2])).toHaveCount(0);
  await cuplik(halamanA, "rh-05-detail-tidak-terdaftar");

  // CSV: baris pengganti tanpa nama dan nomor induk.
  const ekspor = await bff(halamanA, "GET", `/v1/corporate/orders/${idPesanan}/result-summary-export`);
  expect(ekspor.status, ekspor.teks).toBe(200);
  const isi = (JSON.parse(ekspor.teks) as { data: { content: string } }).data.content;
  expect(isi).toContain('"Peserta tidak lagi terdaftar","","Ringkasan tidak tersedia"');
  expect(isi).not.toContain(NAMA[2]);

  // Lintas tenant: HR perusahaan B tetap 404 untuk detail peserta itu.
  const b = await bff(halamanB, "GET", `/v1/corporate/orders/${idPesanan}/result-summaries/${idCitra}`);
  expect(b.status, b.teks).toBe(404);

  // TD-1841 (tinjauan visual saja): tab menu Peserta memakai pola grid tab ponsel detail pesanan (KEPUTUSAN-2920).
  await halamanA.goto(`${E2E.korporat()}/peserta`);
  await expect(halamanA.getByRole("navigation", { name: "Bagian Peserta" })).toBeVisible();
  await cuplik(halamanA, "rh-06-tab-peserta");
});

test("PL-12: peserta yang datanya dihapus tampil 'Peserta tidak lagi terdaftar' di rekap kehadiran, CSV kehadiran, dan tab Peserta pesanan tanpa nama, nomor induk, kontak, atau aksi; HR perusahaan lain tetap 404 (TD-2081, KEPUTUSAN-3106)", async () => {
  // Baris snapshot Citra sudah ditandai hapus di PL-11; kehadirannya dicatat Hadir di PL-8 (syarat ringkasan hasil).
  const idCitra = grup.peserta[2] ?? "";
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}/kehadiran`);
  const tabel = halamanA.getByRole("table", { name: "Kehadiran peserta" });
  await expect(tabel).toBeVisible();
  const baris = tabel.getByRole("row").filter({ hasText: "Peserta tidak lagi terdaftar" });
  await expect(baris).toHaveCount(1);
  await expect(baris).toContainText("Hadir");
  await expect(baris).not.toContainText("Tidak hadir");
  await expect(baris.getByRole("link")).toHaveCount(0);
  await expect(tabel.getByText(NAMA[2])).toHaveCount(0);
  // Jumlah seluruh pesanan tidak berubah: peserta itu tetap terhitung (Ani dan Citra Hadir, Bayu Tidak hadir).
  const ubin = halamanA.getByRole("list", { name: "Jumlah peserta per status kehadiran" });
  await expect(ubin.getByRole("listitem").filter({ hasText: /^Hadir/ })).toContainText(`2dari ${String(NAMA.length)} peserta`);
  await cuplik(halamanA, "pl-12-kehadiran-tidak-terdaftar");

  const rekap = await bff(halamanA, "GET", `/v1/corporate/orders/${idPesanan}/attendance`);
  expect(rekap.status, rekap.teks).toBe(200);
  expect(rekap.teks).not.toContain(NAMA[2]);
  const butir = (JSON.parse(rekap.teks) as { data: { items: Record<string, unknown>[] } }).data.items.find((b) => b["participant_id"] === idCitra);
  expect(butir).toMatchObject({ full_name: null, employee_number: null, registered: false, attendance_status: "attended" });

  // CSV kehadiran: baris pengganti tanpa nama dan nomor induk, status tetap.
  const ekspor = await bff(halamanA, "GET", `/v1/corporate/orders/${idPesanan}/attendance-export`);
  expect(ekspor.status, ekspor.teks).toBe(200);
  const isi = (JSON.parse(ekspor.teks) as { data: { content: string } }).data.content;
  expect(isi).toMatch(/"Peserta tidak lagi terdaftar","","[^"]+","Hadir"/);
  expect(isi).not.toContain(NAMA[2]);
  expect(isi).toContain(`"${NAMA[0]}","PLK-001"`);

  // Tab Peserta pesanan: tanpa nama, kontak tersamar, nomor induk, dan tombol kirim ulang.
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}/peserta`);
  const daftar = halamanA.getByRole("table", { name: "Peserta pesanan" });
  await expect(daftar).toBeVisible();
  const barisPeserta = daftar.getByRole("row").filter({ hasText: "Peserta tidak lagi terdaftar" });
  await expect(barisPeserta).toHaveCount(1);
  await expect(barisPeserta.getByRole("button")).toHaveCount(0);
  await expect(barisPeserta.getByRole("link")).toHaveCount(0);
  await expect(barisPeserta).not.toContainText("@");
  await expect(daftar.getByText(NAMA[2])).toHaveCount(0);
  await cuplik(halamanA, "pl-12-peserta-tidak-terdaftar");
  const peserta = await bff(halamanA, "GET", `/v1/corporate/orders/${idPesanan}/participants`);
  expect(peserta.status, peserta.teks).toBe(200);
  expect(peserta.teks).not.toContain(NAMA[2]);
  const p = (JSON.parse(peserta.teks) as { data: { items: Record<string, unknown>[] } }).data.items.find((b) => b["corporate_participant_id"] === idCitra);
  expect(p).toMatchObject({ full_name: null, employee_number: null, email_masked: null, phone_masked: null, registered: false, invitation: { resend_available: false } });
  // TD-2122: peserta yang tidak lagi terdaftar diurutkan sesudah peserta terdaftar (bukan menurut namanya) di rekap,
  // tab Peserta, dan ringkasan hasil.
  for (const [jalur, kunci] of [
    [`/v1/corporate/orders/${idPesanan}/attendance`, "participant_id"],
    [`/v1/corporate/orders/${idPesanan}/participants`, "corporate_participant_id"],
    [`/v1/corporate/orders/${idPesanan}/result-summaries`, "participant_id"],
  ] as const) {
    const r = await bff(halamanA, "GET", jalur);
    expect(r.status, r.teks).toBe(200);
    const butirJalur = (JSON.parse(r.teks) as { data: { items: Record<string, unknown>[] } }).data.items;
    expect(butirJalur.at(-1)?.[kunci], jalur).toBe(idCitra);
    expect(butirJalur.at(-1)?.["registered"], jalur).toBe(false);
  }
  await expect(daftar.getByRole("row").last()).toContainText("Peserta tidak lagi terdaftar");
  // TD-2120: kirim ulang undangan ke peserta yang tidak lagi terdaftar = 404 yang sama dengan peserta yang tidak ada,
  // tanpa undangan baru.
  const undanganSebelum = sql(
    E2E.dbSuperuser(),
    "SELECT count(*) FROM app.corporate_invitation WHERE corporate_participant_id = :'p'::uuid",
    { p: idCitra },
  );
  const kirimUlang = await bff(halamanA, "POST", `/v1/corporate/orders/${idPesanan}/participants/${idCitra}/invitation-resends`);
  const kirimTidakAda = await bff(halamanA, "POST", `/v1/corporate/orders/${idPesanan}/participants/00000000-0000-7000-8000-000000000000/invitation-resends`);
  expect(kirimUlang.status, kirimUlang.teks).toBe(404);
  expect(kirimTidakAda.status, kirimTidakAda.teks).toBe(404);
  expect(rc(kirimUlang.teks)).toBe(rc(kirimTidakAda.teks));
  expect(
    sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.corporate_invitation WHERE corporate_participant_id = :'p'::uuid", { p: idCitra }),
  ).toBe(undanganSebelum);

  // Lintas tenant: HR perusahaan B tetap 404 untuk ketiga kanal.
  for (const jalur of [
    `/v1/corporate/orders/${idPesanan}/attendance`,
    `/v1/corporate/orders/${idPesanan}/attendance-export`,
    `/v1/corporate/orders/${idPesanan}/participants`,
  ]) {
    const b = await bff(halamanB, "GET", jalur);
    expect(b.status, jalur).toBe(404);
    expect(b.teks).not.toContain(NAMA[0]);
  }
});

test("PL-13: jadwal diundur sesudah peserta hadir; mengubah Hadir menjadi Tidak hadir meminta konfirmasi, batal tidak menulis apa pun (TD-2896, KEPUTUSAN-4032)", async () => {
  const diundur = await bff(cs, "POST", `/backoffice/v1/corporate-orders/${idPesanan}/schedule-changes`, {
    starts_at: mulaiDalam(10 * 24 * 60),
    reason_code: "company_request",
    expected_revision: 1,
  });
  expect(diundur.status, diundur.teks).toBe(200);
  const jumlahCatatan = (): string =>
    sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.corporate_order_attendance WHERE corporate_order_id = :'id'::uuid", { id: idPesanan });
  const sebelum = jumlahCatatan();

  await cs.setViewportSize({ width: 1440, height: 900 });
  await cs.goto(`${E2E.backoffice()}/pesanan-korporat/${idPesanan}`);
  const panel = cs.getByRole("region", { name: "Kehadiran peserta" });
  await expect(panel.getByText("Belum hari pelaksanaan")).toBeVisible();
  const pilih = panel.getByRole("combobox", { name: /^Kehadiran /, disabled: false }).first();
  const label = (await pilih.getAttribute("aria-label")) ?? "";
  await pilih.click();
  await cs.getByRole("option", { name: "Tidak hadir", exact: true }).click();
  const simpan = panel.getByRole("button", { name: "Simpan kehadiran (1)" });
  await simpan.click();
  const konfirmasi = panel.getByRole("group", { name: "Simpan sebagai Tidak hadir?" });
  await expect(konfirmasi).toContainText("tidak dapat dibatalkan sampai hari itu");
  await cuplik(cs, "pl-13-kehadiran-konfirmasi-tidak-hadir");
  // Negatif: batal menutup panel tanpa menulis dan mengembalikan fokus ke tombol simpan.
  await konfirmasi.getByRole("button", { name: "Batal" }).click();
  await expect(konfirmasi).toHaveCount(0);
  await expect(simpan).toBeFocused();
  expect(jumlahCatatan()).toBe(sebelum);

  await simpan.click();
  await konfirmasi.getByRole("button", { name: "Simpan kehadiran" }).click();
  await expect(panel.getByText(/Kehadiran 1 peserta tersimpan\./)).toBeVisible();
  expect(Number(jumlahCatatan())).toBe(Number(sebelum) + 1);
  await expect(panel.getByRole("combobox", { name: label })).toBeDisabled();
});
