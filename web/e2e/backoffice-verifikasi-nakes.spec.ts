// US-203: uji ujung ke ujung verifikasi tenaga kesehatan di Back Office pada peramban sungguhan. Pengajuan dibuat
// langsung di database seperti hasil pendaftaran US-202 B1 (akun realm `nakes`, klinik penaung, STR dan SIP; satu
// pengajuan tanpa berkas karena berkas menyusul di B2). Verifikator membuka antrean lewat menu, membuka detail,
// mencatat konfirmasi afiliasi klinik (AC1), lalu menyetujui (AC1/AC2; tombol nonaktif sebelum syarat terpenuhi);
// pengajuan lain ditolak dengan alasan dari daftar (AC3); setiap keputusan memberi tahu tenaga kesehatan lewat kotak
// notifikasi dan antrean email tenaga kesehatan (TD-1003); peran lain tidak melihat menu dan ditolak. Data sintetis.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-verifikasi-nakes.spec.ts` (stack sekali pakai),
// bukan oleh vitest atau scripts/verify.sh. Mode serial. Cuplikan desktop dan ponsel hanya bila `E2E_CUPLIKAN` diisi.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { masuk } from "./lib/alur.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin, sql, uuidv7 } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";

test.describe.configure({ mode: "serial" });

const konteks: BrowserContext[] = [];
const AKHIRAN = String(Date.now()).slice(-6);
const NAMA_LENGKAP = `dr. Nakes Uji ${AKHIRAN}`;
const NAMA_TANPA_BERKAS = `Psikolog Uji ${AKHIRAN}`;
let verifikator: Page;
let layanan: Page;
let lengkap = "";
let tanpaBerkas = "";

async function konteksBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/** Pengajuan tenaga kesehatan sintetis (bentuk data US-202 B1); `berkas` = STR dan SIP sudah berberkas. */
function pengajuan(nama: string, profesi: string, berkas: boolean): string {
  const [klinik, akun, nakes] = [uuidv7(), uuidv7(), uuidv7()];
  const [berkasStr, berkasSip] = [uuidv7(), uuidv7()];
  const db = E2E.dbSuperuser();
  sql(
    db,
    `INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone,
                              system_source, lifecycle_status, integration_status, integration_status_changed_at)
     VALUES (:'k', :'kn', :'kn', 'clinic', 'Jl. Klinik Uji No. 2', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta',
             'rme_minimal', 'active', 'not_started', now());
     INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
     VALUES (:'a', 'health_worker', 'nakes', NULL, :'e', 'pending_provisioning', now(), :'n');
     INSERT INTO app.health_worker (id, account_id, partner_id, full_name, profession, verification_status)
     VALUES (:'h', :'a', :'k', :'n', :'p', 'pending');`,
    { k: klinik, kn: `Klinik Sehat Uji ${AKHIRAN}`, a: akun, e: `nakes-${akun}@contoh.invalid`, n: nama, h: nakes, p: profesi },
  );
  if (berkas) {
    sql(
      db,
      `INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at)
       VALUES (:'f1', 'license_document', :'o1', 'health_worker_license', 'image/png', 1024, '\\x00', now()),
              (:'f2', 'license_document', :'o2', 'health_worker_license', 'image/png', 1024, '\\x00', now());`,
      { f1: berkasStr, f2: berkasSip, o1: `uji/${berkasStr}`, o2: `uji/${berkasSip}` },
    );
  }
  sql(
    db,
    `INSERT INTO app.health_worker_license (id, health_worker_id, document_type_code, document_number, expires_on, file_id, review_status)
     VALUES (:'l1', :'h', 'str', 'STR-UJI-${AKHIRAN}', NULL, NULLIF(:'f1', '')::uuid, 'pending'),
            (:'l2', :'h', 'sip', 'SIP-UJI-${AKHIRAN}', '2031-06-30', NULLIF(:'f2', '')::uuid, 'pending');`,
    { l1: uuidv7(), l2: uuidv7(), h: nakes, f1: berkas ? berkasStr : "", f2: berkas ? berkasSip : "" },
  );
  return nakes;
}

/** Pemberitahuan tenaga kesehatan `nakes` (TD-1003): kode kejadian di kotak notifikasinya dan jumlah job emailnya. */
function pemberitahuan(nakes: string): { kejadian: string; email: string } {
  const db = E2E.dbSuperuser();
  return {
    kejadian: sql(
      db,
      `SELECT coalesce(string_agg(n.event_type, ',' ORDER BY n.created_at), '') FROM app.in_app_notification n
         JOIN app.health_worker h ON h.account_id = n.recipient_account_id WHERE h.id = :'h'`,
      { h: nakes },
    ),
    email: sql(
      db,
      `SELECT count(*) FROM app.job j JOIN app.health_worker h ON j.payload ->> 'account_id' = h.account_id::text
        WHERE h.id = :'h' AND j.job_type = 'notification_practitioner_email'`,
      { h: nakes },
    ),
  };
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  lengkap = pengajuan(NAMA_LENGKAP, "doctor", true);
  tanpaBerkas = pengajuan(NAMA_TANPA_BERKAS, "psychologist", false);
  const [v, cs] = [await buatAdmin("verifikator-nakes", ["verifier"]), await buatAdmin("layanan-nakes", ["customer_service"])];
  verifikator = await konteksBaru(browser);
  await masuk(verifikator, E2E.backoffice(), v.akun);
  layanan = await konteksBaru(browser);
  await masuk(layanan, E2E.backoffice(), cs.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("NK-1: Verifikator membuka antrean lewat menu; pengajuan tampil dengan klinik dan kesiapan", async () => {
  const p = verifikator;
  await p.goto(`${E2E.backoffice()}/aplikasi/tenaga-kesehatan`);
  const menu = p.locator(`a[href="/verifikasi-nakes"]:visible`);
  if ((await menu.count()) === 0) await p.getByRole("button", { name: /^Lainnya/ }).click();
  await menu.first().click();
  await expect(p.getByRole("heading", { level: 1, name: "Verifikasi tenaga kesehatan" })).toBeVisible();
  const tabel = p.getByRole("table", { name: "Antrean verifikasi tenaga kesehatan" });
  // Antrean terlama dulu dan bisa panjang: muat halaman berikutnya sampai pengajuan uji tampil.
  for (let i = 0; i < 20 && (await tabel.getByRole("row").filter({ hasText: NAMA_LENGKAP }).count()) === 0; i++) {
    const berikut = p.getByRole("button", { name: "Muat berikutnya" });
    if ((await berikut.count()) === 0) break;
    await berikut.click();
  }
  const baris = tabel.getByRole("row").filter({ hasText: NAMA_LENGKAP });
  await expect(baris).toContainText("Menunggu verifikasi");
  await expect(baris).toContainText("Dokter");
  await expect(baris).toContainText("Berkas STR dan SIP: terpenuhi");
  await expect(baris).toContainText("Konfirmasi klinik dicatat: belum");
  await cuplik(p, "01-antrean");
});

test("NK-2: detail tanpa berkas tidak menampilkan tombol Buka dan tidak dapat disetujui", async () => {
  const p = verifikator;
  await p.goto(`${E2E.backoffice()}/verifikasi-nakes/${tanpaBerkas}`);
  await expect(p.getByRole("heading", { level: 1, name: NAMA_TANPA_BERKAS })).toBeVisible();
  await expect(p.getByText("Berkas belum diunggah tenaga kesehatan.")).toHaveCount(2);
  await expect(p.getByRole("button", { name: /^Buka berkas/ })).toHaveCount(0);
  await expect(p.getByRole("button", { name: "Setujui tenaga kesehatan" })).toBeDisabled();
  await cuplik(p, "02-detail-tanpa-berkas");
});

test("NK-3: konfirmasi afiliasi dicatat lalu pengajuan disetujui", async () => {
  const p = verifikator;
  await p.goto(`${E2E.backoffice()}/verifikasi-nakes/${lengkap}`);
  await expect(p.getByRole("heading", { level: 1, name: NAMA_LENGKAP })).toBeVisible();
  await expect(p.getByRole("button", { name: /^Buka berkas/ })).toHaveCount(2);
  await expect(p.getByRole("button", { name: "Setujui tenaga kesehatan" })).toBeDisabled();
  await p.getByRole("button", { name: "Simpan konfirmasi" }).click();
  await expect(p.getByText("Isi tanggal konfirmasi.")).toBeVisible();
  await cuplik(p, "03-detail-afiliasi-galat");
  const hariIni = new Intl.DateTimeFormat("en-CA", { timeZone: "Asia/Jakarta" }).format(new Date());
  await p.getByLabel("Tanggal konfirmasi").fill(hariIni);
  await p.getByLabel("Nama petugas klinik").fill("Petugas Klinik Uji");
  await p.getByLabel("Cara konfirmasi").fill("Telepon ke nomor resmi klinik");
  await p.getByRole("button", { name: "Simpan konfirmasi" }).click();
  await expect(p.getByText("Konfirmasi afiliasi tersimpan")).toBeVisible();
  await expect(p.getByRole("list", { name: "Syarat persetujuan" })).toContainText("Konfirmasi klinik dicatat: terpenuhi");
  await expect(p.getByRole("button", { name: "Setujui tenaga kesehatan" })).toBeEnabled();
  await cuplik(p, "04-detail-siap-disetujui");
  await p.getByRole("button", { name: "Setujui tenaga kesehatan" }).click();
  const dialog = p.getByRole("alertdialog");
  await expect(dialog).toBeVisible();
  await cuplik(p, "05-dialog-setujui");
  await dialog.getByRole("button", { name: "Setujui tenaga kesehatan" }).click();
  await expect(p.getByText("Tenaga kesehatan disetujui")).toBeVisible();
  expect(sql(E2E.dbSuperuser(), "SELECT verification_status FROM app.health_worker WHERE id = :'h'", { h: lengkap })).toBe("approved");
  expect(
    sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.health_worker_license WHERE health_worker_id = :'h' AND review_status = 'approved'", { h: lengkap }),
  ).toBe("2");
  expect(pemberitahuan(lengkap)).toEqual({ kejadian: "practitioner_verification_approved", email: "1" });
  await cuplik(p, "06-detail-disetujui");
});

test("NK-4: pengajuan ditolak dengan alasan dari daftar", async () => {
  const p = verifikator;
  await p.goto(`${E2E.backoffice()}/verifikasi-nakes/${tanpaBerkas}`);
  await p.getByRole("button", { name: "Tolak pengajuan" }).click();
  const dialog = p.getByRole("alertdialog");
  await dialog.getByRole("button", { name: "Tolak pengajuan" }).click();
  await expect(dialog.getByText("Pilih alasan penolakan.")).toBeVisible();
  expect(pemberitahuan(tanpaBerkas)).toEqual({ kejadian: "", email: "0" });
  await cuplik(p, "07-dialog-tolak");
  await dialog.getByLabel("Alasan penolakan").selectOption("sip_document_invalid");
  await dialog.getByRole("button", { name: "Tolak pengajuan" }).click();
  await expect(p.getByText("Pengajuan ditolak")).toBeVisible();
  expect(
    sql(E2E.dbSuperuser(), "SELECT decision || ':' || reason_code FROM app.health_worker_verification_decision WHERE health_worker_id = :'h'", {
      h: tanpaBerkas,
    }),
  ).toBe("rejected:sip_document_invalid");
  expect(pemberitahuan(tanpaBerkas)).toEqual({ kejadian: "practitioner_verification_rejected", email: "1" });
  await cuplik(p, "08-detail-ditolak");
});

test("NK-5: Layanan Pelanggan tidak melihat menu dan ditolak", async () => {
  await layanan.goto(`${E2E.backoffice()}/aplikasi/tenaga-kesehatan`);
  await expect(layanan.locator(`a[href="/verifikasi-nakes"]`)).toHaveCount(0);
  await layanan.goto(`${E2E.backoffice()}/verifikasi-nakes`);
  await expect(layanan.getByText("Menu ini hanya untuk Verifikator.")).toBeVisible();
});
