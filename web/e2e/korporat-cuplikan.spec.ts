// Cuplikan layar seluruh halaman web korporat untuk tinjauan visual (restyle arah B "Hangat modern", keputusan owner
// 2026-12-07). Bukan uji perilaku: tidak menambah atau mengganti asersi spesifikasi lain; hanya berjalan bila
// E2E_CUPLIKAN=<direktori lokal> diisi, selain itu dilewati.
//
// Pakai: E2E_CUPLIKAN=/jalur/absolut bash scripts/e2e-korporat.sh korporat-cuplikan.spec.ts
//
// Setiap halaman difoto penuh pada lebar desktop 1440 dan ponsel 390. Data seluruhnya sintetis (domain `uji.invalid`,
// NIB/NPWP acak, nama dari mockup yang disetujui `docs/design/korporat-2026-12/arah-B/arah-B.html`); rahasia uji tidak
// pernah tampil di halaman yang difoto (halaman Keycloak tidak difoto).

import { randomBytes } from "node:crypto";
import { expect, test, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";
import { LABEL_DOKUMEN, aktivasiDariEmail, dataPerusahaan, daftarPerusahaan, jeda, masuk, masukPertama, unggahDokumen } from "./lib/alur.ts";
import { bff } from "./lib/bff.ts";
import { buatAdmin, emailAcak, passwordAcak, sql, uuidv7 } from "./lib/fixture.ts";
import { pasangTarifPpn } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";
import { invoiceLewatJatuhTempo } from "./lib/tagihan.ts";

const DIR = process.env["E2E_CUPLIKAN"] ?? "";

test.describe.configure({ mode: "serial" });
test.skip(DIR === "", "cuplikan tinjauan visual: isi E2E_CUPLIKAN=<direktori>");

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

const konteks: BrowserContext[] = [];
const emailTerpakai = new Set<string>();

async function konteksBaru(browser: Browser): Promise<Page> {
  // bypassCSP: unggah dokumen ke object storage uji http (TD-190) dan gaya font cuplikan di bawah.
  const k = await browser.newContext({ bypassCSP: true, locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  konteks.push(k);
  return k.newPage();
}

/**
 * Foto halaman penuh di dua lebar. Di dalam image Playwright `system-ui` jatuh ke font tanpa huruf tebal; khusus
 * cuplikan tumpukan font isi (`--f-sans`) diganti Liberation Sans (metrik Arial, anggota tumpukan DG §3.3). Judul
 * tetap memakai Instrument Sans lokal (`--f-heading`, app/font.ts) seperti di peramban pengguna.
 */
async function foto(p: Page, nama: string, tunggu?: Locator): Promise<void> {
  if (tunggu !== undefined) await expect(tunggu.first()).toBeVisible();
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' });
  await p.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    // Gulir ke atas dulu: foto halaman penuh setelah wizard menggulir membuat kepala sticky tergambar di tengah.
    await p.evaluate(() => {
      window.scrollTo(0, 0);
    });
    await jeda(500);
    await p.screenshot({ path: `${DIR}/${nama}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize({ width: 1440, height: 900 });
}

const h1 = (p: Page, nama?: string | RegExp) => p.getByRole("heading", { level: 1, ...(nama === undefined ? {} : { name: nama }) });

/** Paket katalog sintetis dengan nama dari mockup arah B (pola lib/katalog.ts buatPaket). */
function paket(rekananId: string, nama: string, deskripsi: string, jenis: string, harga: number, onsite: boolean): void {
  const tipe = uuidv7();
  const penawaran = uuidv7();
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.service_type (id, code, name, description, package_kind, tax_treatment)
       VALUES (:'tipe', :'kode', :'nama', :'deskripsi', :'jenis', 'taxable');
     INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available)
       VALUES (:'penawaran', :'rekanan', :'tipe', ${onsite ? "true" : "false"});
     INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from)
       VALUES ('${uuidv7()}', :'penawaran', ${String(harga)}, 10, 500, now());`,
    { tipe, penawaran, rekanan: rekananId, nama, deskripsi, jenis, kode: `cuplikan_${randomBytes(3).toString("hex")}` },
  );
}

function rekanan(nama: string, jenis: "clinic" | "lab"): string {
  const id = uuidv7();
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name,
                              time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at)
       VALUES (:'id', :'nama', :'nama', :'jenis', 'Jl. Contoh Sintetis No. 12', 'DKI Jakarta', 'Jakarta Selatan',
               'Asia/Jakarta', 'own_system', 'active', 'active', now());
     INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from)
       VALUES ('${uuidv7()}', :'id', 'percent', 1000, now());
     -- CR-057 Paket 1B: profil pajak PKP sintetis (NPWP dummy nol), bukan data pajak sungguhan.
     INSERT INTO app.partner_tax_profile (id, partner_id, is_pkp, npwp, effective_from)
       VALUES ('${uuidv7()}', :'id', true, '0000000000000000', now());`,
    { id, nama, jenis },
  );
  return id;
}

const GRUP = [
  "Kantor Pusat Jakarta",
  "Tim Produksi Shift A",
  "Tim Produksi Shift B",
  "Gudang Cikarang",
  "Sales Area Jabodetabek",
  "Keuangan dan Akuntansi",
  "Manajemen",
  "Karyawan Baru Okt–Nov 2026",
] as const;

/** Peserta dari tabel mockup arah B: nama, nomor induk, nomor HP sintetis (0812...), indeks grup. */
const PESERTA: readonly { nama: string; induk: string | null; hp: string | null; email: boolean; grup: number[] }[] = [
  { nama: "Agus Setiawan", induk: "KRY-0101", hp: "081200004410", email: true, grup: [0, 5] },
  { nama: "Anita Prasetyo", induk: "KRY-0102", hp: "081200002204", email: true, grup: [6] },
  { nama: "Bayu Saputra", induk: "KRY-0103", hp: "081200001196", email: true, grup: [1] },
  { nama: "Budi Santoso", induk: "KRY-0104", hp: "081200007788", email: true, grup: [5, 7] },
  { nama: "Citra Dewanti", induk: "KRY-0105", hp: "081200006015", email: true, grup: [4] },
  { nama: "Dedi Kurniawan", induk: "KRY-0106", hp: "081200003391", email: true, grup: [3] },
  { nama: "Dewi Lestari", induk: null, hp: "081200002051", email: true, grup: [2] },
  { nama: "Eka Wijayanti", induk: "KRY-0108", hp: "081200001873", email: true, grup: [0] },
  { nama: "Fajar Nugroho", induk: "KRY-0109", hp: null, email: true, grup: [1] },
  { nama: "Gunawan Hartono", induk: "KRY-0110", hp: "081200004020", email: false, grup: [] },
];

let hr: Page;
let namaLayananMcu = "";
let idPeserta = "";
let idGrup = "";

test.beforeAll(() => {
  test.setTimeout(900_000);
  pasangTarifPpn(1_100);
  const klinik = rekanan("Klinik Pratama Contoh Sudirman", "clinic");
  const lab = rekanan("Lab Contoh Kuningan", "lab");
  namaLayananMcu = "MCU Dasar Karyawan";
  paket(klinik, namaLayananMcu, "Pemeriksaan fisik, tekanan darah, gula darah, dan kolesterol di klinik rekanan.", "mass_mcu", 300_000, true);
  paket(klinik, "Vaksinasi Influenza", "Vaksin influenza untuk karyawan, di klinik rekanan.", "mass_vaccination", 180_000, true);
  paket(lab, "Pemeriksaan Gula Darah dan Kolesterol", "Gula darah, kolesterol, fungsi ginjal, dan lainnya.", "mass_lab", 150_000, false);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("C-1: halaman publik dan status", async ({ browser }) => {
  const p = await konteksBaru(browser);
  await p.goto(`${E2E.korporat()}/daftar`);
  await foto(p, "01-daftar-langkah-1", h1(p));
  await p.goto(`${E2E.korporat()}/bantuan-akses`);
  await foto(p, "02-bantuan-akses", h1(p));
  await p.goto(`${E2E.korporat()}/bantuan-akses/batal`);
  await foto(p, "03-bantuan-akses-batal", h1(p));
  await p.goto(`${E2E.korporat()}/akun-nonaktif`);
  await foto(p, "04-akun-nonaktif", h1(p));
  await p.goto(`${E2E.korporat()}/masuk-gagal`);
  await foto(p, "05-masuk-gagal", h1(p));
  await p.goto(`${E2E.korporat()}/halaman-yang-tidak-ada`);
  await foto(p, "06-tidak-ditemukan", h1(p));
});

test("C-2: pendaftaran, verifikasi, Beranda sebelum dan sesudah aktif", async ({ browser }) => {
  test.setTimeout(900_000);
  const data = { ...dataPerusahaan("C"), namaBadan: "PT Sinar Contoh Nusantara", namaHr: "Rina Kartika" };
  const akun = akunBaru(data.emailHr, passwordAcak());
  hr = await konteksBaru(browser);
  await hr.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(hr, data);
  await foto(hr, "07-daftar-periksa-email", h1(hr, "Periksa email Anda"));
  await aktivasiDariEmail(hr, akun, emailTerpakai);
  await masukPertama(hr, E2E.korporat(), akun);
  await hr.goto(`${E2E.korporat()}/`);
  await foto(hr, "10-beranda-belum-lengkap", hr.locator("[data-status]"));
  await hr.goto(`${E2E.korporat()}/verifikasi`);
  await foto(hr, "11-verifikasi-belum-lengkap", hr.locator(".kp-baris-status"));
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(hr, label, 70 + i * 35);
  await hr.goto(`${E2E.korporat()}/`);
  await foto(hr, "12-beranda-diperiksa", hr.locator("[data-status]"));
  const verifikator = await buatAdmin("verifikator-cuplikan", ["verifier"]);
  const vp = await konteksBaru(browser);
  await masuk(vp, E2E.backoffice(), verifikator.akun);
  await vp.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await vp.getByRole("button", { name: `Buka pengajuan ${data.namaBadan}` }).click();
  await vp.getByRole("region", { name: "Detail perusahaan" }).getByRole("button", { name: "Setujui" }).click();
  await expect(vp.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();
  await hr.goto(`${E2E.korporat()}/`);
  // Dasbor perusahaan Aktif yang baru disetujui (KEPUTUSAN-1439): angka nol dan daftar kosong.
  await foto(hr, "13-beranda-aktif-kosong", hr.getByText("Tidak ada invoice atau pesanan yang menunggu pembayaran."));
  await hr.goto(`${E2E.korporat()}/verifikasi`);
  await foto(hr, "14-verifikasi-aktif", hr.getByText("Perusahaan Anda sudah terverifikasi", { exact: true }));
  invoiceLewatJatuhTempo(data.nib, data.emailHr, namaLayananMcu, 40, 30);
});

test("C-3: katalog", async () => {
  await hr.goto(`${E2E.korporat()}/katalog`);
  await foto(hr, "20-katalog", hr.getByRole("article"));
});

test("C-4: peserta, grup, Tim HR, pemulihan akses", async () => {
  test.setTimeout(600_000);
  await hr.goto(`${E2E.korporat()}/peserta`);
  await foto(hr, "30-peserta-kosong", hr.getByRole("region", { name: "Belum ada peserta" }));
  const idGrupList: string[] = [];
  for (const nama of GRUP) {
    const id = uuidv7();
    const r = await bff(hr, "POST", "/v1/corporate/participant-groups", { corporate_participant_group_id: id, name: nama });
    expect(r.status, r.teks).toBe(201);
    idGrupList.push(id);
  }
  idGrup = idGrupList[0] ?? "";
  for (const x of PESERTA) {
    const id = uuidv7();
    const r = await bff(hr, "POST", "/v1/corporate/participants", {
      corporate_participant_id: id,
      full_name: x.nama,
      ...(x.email ? { email: emailAcak(x.nama.split(" ")[0]?.toLowerCase() ?? "peserta") } : {}),
      ...(x.hp === null ? {} : { phone: x.hp }),
      birth_date: "1990-05-17",
      ...(x.induk === null ? {} : { employee_number: x.induk }),
      ...(x.grup.length > 0 ? { group_ids: x.grup.map((i) => idGrupList[i] ?? "") } : {}),
    });
    expect(r.status, r.teks).toBe(201);
    if (idPeserta === "") idPeserta = id;
  }
  await hr.goto(`${E2E.korporat()}/peserta`);
  await foto(hr, "31-peserta", hr.getByRole("table"));
  // Seragam dengan filter layanan: saringan grup memakai Select bergaya (daftar terbuka difoto).
  await hr.getByLabel("Grup:").click();
  await foto(hr, "cr-seragam-peserta-saring-dropdown", hr.getByRole("listbox"));
  await hr.getByRole("option", { name: "Kantor Pusat Jakarta" }).click();
  await foto(hr, "cr-seragam-peserta-saring-dipilih", hr.getByText("Grup: Kantor Pusat Jakarta"));
  await foto(hr, "32-peserta-saring-grup", hr.getByRole("table"));
  await hr.goto(`${E2E.korporat()}/peserta/tambah`);
  await foto(hr, "33-tambah-peserta", h1(hr));
  await hr.getByRole("button", { name: /^Simpan/ }).first().click();
  await foto(hr, "34-tambah-peserta-galat", hr.locator(".rs-field__error"));
  await hr.getByRole("group", { name: "Tanggal lahir" }).getByLabel("Bulan", { exact: true }).click();
  await foto(hr, "cr-seragam-tambah-bulan-dropdown", hr.getByRole("listbox"));
  await hr.getByRole("option", { name: "Mei" }).click();
  await foto(hr, "cr-seragam-tambah-bulan-dipilih", hr.getByRole("group", { name: "Tanggal lahir" }));
  await hr.goto(`${E2E.korporat()}/peserta/impor`);
  await expect(hr.getByLabel("Masukkan ke grup (opsional)")).toBeEnabled();
  await hr.getByLabel("Masukkan ke grup (opsional)").click();
  await foto(hr, "cr-seragam-impor-grup-dropdown", hr.getByRole("listbox"));
  await hr.getByRole("option", { name: "Kantor Pusat Jakarta" }).click();
  await foto(hr, "cr-seragam-impor-grup-dipilih", hr.getByRole("combobox", { name: "Masukkan ke grup (opsional)" }));
  // TD-1120: hasil per baris (baris baru, terdaftar, galat, ganda) di ponsel; hanya pratinjau, tidak dikonfirmasi, jadi
  // peserta dan grup untuk C-4b tidak berubah.
  await hr.getByLabel("Pilih berkas Excel atau CSV").setInputFiles({
    name: "karyawan-baru.csv",
    mimeType: "text/csv",
    buffer: Buffer.from(
      "nama,email,nomor_hp,tanggal_lahir,nomor_induk_karyawan\r\n" +
        "Rudi Hermawan,rudi.hermawan@uji.invalid,081200009001,1991-04-12,KRY-0111\r\n" +
        "Agus Setiawan,,081200004410,1990-05-17,KRY-0101\r\n" +
        "Sari Wulandari,sari-bukan-email,,1993-08-21,\r\n" +
        "Tono Prasetyo,,081200009001,1989-11-02,\r\n",
      "utf8",
    ),
  });
  await hr.getByRole("button", { name: "Periksa berkas" }).click();
  await foto(hr, "39-impor-hasil-per-baris", hr.getByRole("table", { name: "Hasil pemeriksaan per baris berkas" }));
  await hr.goto(`${E2E.korporat()}/profil-perusahaan`);
  await foto(hr, "cr-seragam-profil-perusahaan", hr.getByRole("heading", { name: "Tim HR" }));
  await hr.goto(`${E2E.korporat()}/peserta/${idPeserta}`);
  await foto(hr, "35-detail-peserta", h1(hr, "Agus Setiawan"));
  await hr.goto(`${E2E.korporat()}/peserta/grup`);
  await foto(hr, "36-daftar-grup", hr.getByRole("table"));
  await hr.getByRole("button", { name: "Buat grup" }).click();
  await foto(hr, "37-dialog-buat-grup", hr.getByRole("dialog"));
  await hr.keyboard.press("Escape");
  await hr.goto(`${E2E.korporat()}/peserta/grup/${idGrup}`);
  await foto(hr, "38-detail-grup", h1(hr, "Kantor Pusat Jakarta"));
  await hr.goto(`${E2E.korporat()}/kelola-hr`);
  await foto(hr, "40-tim-hr", h1(hr));
  await hr.getByRole("button", { name: "Undang rekan HR" }).click();
  await foto(hr, "41-tim-hr-undang", hr.getByLabel("Email HR yang diundang"));
  await hr.goto(`${E2E.korporat()}/kelola-hr/pemulihan-akses`);
  await foto(hr, "42-pemulihan-akses", h1(hr));
});

test("C-4b: wizard pesanan dengan grup (CR-051 P4), pesanan dibuat, daftar, detail dan peserta pesanan, tagihan", async () => {
  test.setTimeout(600_000);
  await hr.goto(`${E2E.korporat()}/pesanan/baru`);
  await foto(hr, "21-wizard-1-paket", hr.getByRole("article"));
  // CR-056: filter per provider dan jenis layanan (dua filter aktif), lalu kembali ke semua layanan.
  const saring = hr.getByRole("group", { name: "Saring layanan" });
  await saring.getByRole("combobox", { name: "Provider" }).click();
  await hr.getByRole("option", { name: "Klinik Pratama Contoh Sudirman" }).click();
  await saring.getByRole("button", { name: "Vaksinasi" }).click();
  await expect(saring.getByRole("status")).toContainText(/Menampilkan 1 dari \d+ layanan/);
  await foto(hr, "cr056-wizard-1-layanan-filter", saring);
  await saring.getByRole("button", { name: "Atur ulang filter" }).click();
  await expect(saring.getByRole("status")).toContainText(/Menampilkan (\d+) dari \1 layanan/);
  await hr.getByRole("button", { name: `Pilih layanan ${namaLayananMcu} di Klinik Pratama Contoh Sudirman` }).click();
  await foto(hr, "21-wizard-2-lokasi", hr.getByRole("heading", { level: 2, name: "Lokasi pelaksanaan" }));
  // Kartu terpilih di langkah 1 (tinjauan FE Director P4): kembali, foto, lalu lanjut lagi lewat kartu yang sama.
  await hr.getByRole("button", { name: "Kembali" }).click();
  await foto(hr, "21-wizard-1-paket-terpilih", hr.getByText("Dipilih", { exact: true }));
  await hr.getByRole("button", { name: `Layanan terpilih ${namaLayananMcu} di Klinik Pratama Contoh Sudirman` }).click();
  await expect(hr.getByRole("heading", { level: 2, name: "Lokasi pelaksanaan" })).toBeVisible();
  await hr.getByLabel(/Di kantor perusahaan/).check();
  await hr.getByLabel("Alamat pelaksanaan").fill("Jl. Contoh Raya No. 12, Jakarta Selatan");
  await hr.getByRole("button", { name: "Lanjut ke peserta" }).click();
  await foto(hr, "21-wizard-3-peserta-semua", hr.getByRole("table", { name: "Pratinjau peserta pesanan" }));
  await hr.getByRole("checkbox", { name: /^Kantor Pusat Jakarta/ }).check();
  await hr.getByRole("checkbox", { name: /^Keuangan dan Akuntansi/ }).check();
  await expect(hr.locator(".kp-jumlah-terpilih__angka strong")).toHaveText("3");
  await foto(hr, "21-wizard-3-peserta-grup", hr.getByRole("table", { name: "Pratinjau peserta pesanan" }));
  await hr.getByRole("button", { name: "Lanjut ke ringkasan" }).click();
  await foto(hr, "22-wizard-4-ringkasan", hr.getByRole("heading", { level: 2, name: "Ringkasan dan konfirmasi" }));
  await hr.getByLabel("Saya menyetujui syarat dan ketentuan pemesanan layanan korporat Ruang Sehat.").check();
  await hr.getByRole("button", { name: "Konfirmasi pesanan dan terbitkan invoice" }).click();
  await hr.waitForURL(/\/pesanan\/[0-9a-f-]{36}\/dibuat$/);
  await foto(hr, "23-pesanan-dibuat", h1(hr, "Pesanan dibuat dan invoice terbit"));
  const idPesanan = new URL(hr.url()).pathname.split("/")[2] ?? "";
  await hr.goto(`${E2E.korporat()}/pesanan`);
  await foto(hr, "24-daftar-pesanan", hr.getByRole("table"));
  await hr.goto(`${E2E.korporat()}/pesanan/${idPesanan}`);
  await foto(hr, "25-detail-pesanan", h1(hr));
  await hr.goto(`${E2E.korporat()}/pesanan/${idPesanan}/peserta`);
  await foto(hr, "25-peserta-pesanan", hr.getByRole("table", { name: "Peserta pesanan" }));
  await hr.goto(`${E2E.korporat()}/pesanan/${uuidv7()}`);
  await foto(hr, "26-pesanan-tidak-ditemukan", h1(hr, "Data tidak ditemukan"));
  await hr.goto(`${E2E.korporat()}/tagihan`);
  await foto(hr, "27-daftar-tagihan", hr.getByRole("table"));
  await hr.getByRole("table").getByRole("link").first().click();
  await hr.waitForURL(/\/tagihan\/[^/]+$/);
  await foto(hr, "28-detail-tagihan", h1(hr, /^Invoice /));
});


test("C-5: dasbor Beranda perusahaan Aktif dengan data dan saat ringkasan gagal (KEPUTUSAN-1439, TD-500)", async () => {
  // Data dari C-2 (invoice lewat jatuh tempo), C-4 (peserta dan grup), dan C-4b (pesanan menunggu pembayaran).
  await hr.goto(`${E2E.korporat()}/`);
  await expect(hr.locator(".kp-perusahaan")).toContainText("PT Sinar Contoh Nusantara");
  await expect(hr.locator(".kp-pengguna")).toContainText("Rina Kartika");
  await foto(hr, "15-beranda-aktif-data", hr.getByRole("heading", { level: 2, name: "Invoice perlu dibayar" }));
  // Galat ringkasan: respons BFF dicegat menjadi 503 (bukan kegagalan sungguhan; tampilan keadaan galat saja).
  await hr.route("**/bff/v1/corporate/home-summary", (r) => r.fulfill({ status: 503, contentType: "application/json", body: "{}" }));
  await hr.goto(`${E2E.korporat()}/`);
  await foto(hr, "16-beranda-galat", hr.getByText("Ringkasan belum bisa dimuat"));
  await hr.unroute("**/bff/v1/corporate/home-summary");
});
