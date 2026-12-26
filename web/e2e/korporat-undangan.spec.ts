// US-1908 sisi HR ujung ke ujung di peramban sungguhan: HR mengirim undangan dari tab Peserta pesanan yang sudah lunas,
// peserta menjawab lewat API pasien sungguhan (aplikasi mobile ada di repositori terpisah, CR-019; diperankan test seperti
// lib/pasien.ts), dan HR melihat semua status undangan di layar: Terkirim (dengan batas berlaku), Diterima, Ditolak (tanpa
// alasan), Gagal kirim, dan Kedaluwarsa, tanpa data akun pasien (AC8). Negatif: email akun berbeda (AC4, 3137), tautan
// yang sudah dipakai atau tidak dikenal (AC5, 3136 seragam tanpa nama perusahaan), HR perusahaan lain 404 sama dengan
// pesanan yang tidak ada, dan E-13/E-18 bertenant di audit.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-undangan.spec.ts` (stack sekali pakai; KEPUTUSAN-816/820),
// bukan oleh vitest atau scripts/verify.sh. Mode serial, skenario berbagi keadaan.
//
// Pekerja undangan sengaja tidak diberi pengaturan di E2E (scripts/e2e-korporat.sh, korporat-pesan PS-8), dan tiruan SES
// tidak terjangkau dari host (TD-617), jadi hasil pengiriman email diperankan fixture SQL superuser yang menulis persis
// baris yang ditulis pekerja (`corporate/invitation/worker.rs`: hash SHA-256 token base64url 43 karakter, riwayat status
// versi berikutnya oleh `system`, proyeksi maju satu versi); penjaga database (rantai versi, proyeksi maju saja, satu
// undangan hidup per peserta) tetap berlaku. Pengiriman email sungguhan, percobaan ulang, dan batas laju kirim ulang diuji di
// apps/rs-backend/tests/corporate_invitations.rs. Undangan kedaluwarsa dibuat fixture dengan waktu lampau karena batas
// berlaku dihitung dari jam aplikasi (pola lib/tagihan.ts). Data sintetis; token hanya di memori proses test.
// Cuplikan desktop 1440 dan ponsel 390 hanya bila `E2E_CUPLIKAN=<direktori lokal>` diisi (lib/cuplikan.ts).

import { createHash, randomBytes } from "node:crypto";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import {
  LABEL_DOKUMEN,
  aktivasiDariEmail,
  dataPerusahaan,
  daftarPerusahaan,
  masuk,
  masukPertama,
  unggahDokumen,
  type DataPerusahaan,
} from "./lib/alur.ts";
import { RC } from "../packages/api-client/src/amplop.ts";
import { sqlAudit, tungguRelayAudit } from "./lib/audit.ts";
import { bff, rc, tanpaKorelasi } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin, passwordAcak, sql, uuidv7 } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn, type PaketUji } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";
import { apiPasien, pasienAktif, penerimaPemilik, type PasienAktif } from "./lib/pasien.ts";
import { buatGrupPeserta, type GrupUji } from "./lib/peserta-pesanan.ts";

test.describe.configure({ mode: "serial" });

/** Nama peserta sintetis, urut pembuatan grup (nama diganti supaya baris tabel mudah dikenali). */
const NAMA = ["Ani Undangan", "Bayu Undangan", "Citra Undangan", "Dewi Undangan", "Eko Undangan"] as const;
const ANI = 0;
const BAYU = 1;
const CITRA = 2;
const DEWI = 3;
const EKO = 4;
/** Undangan tidak berlaku (AC5) dan email akun berbeda (AC4); docs/05-response-codes.md, KEPUTUSAN-1645. */
const RC_TIDAK_BERLAKU = RC.undanganTidakBerlaku;
const RC_EMAIL_BERBEDA = RC.undanganEmailBerbeda;

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let perusahaanA: DataPerusahaan;
let halamanA: Page;
let halamanB: Page;
let paket: PaketUji;
let grup: GrupUji;
let idPesanan = "";
let idKlienA = "";
let ani: PasienAktif;
let bayu: PasienAktif;
let penerimaAni = "";
/** Token tautan per peserta (hanya di memori proses test), diisi saat pengiriman diperankan fixture. */
const token = new Map<number, string>();

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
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

function nama(i: number): string {
  return NAMA[i] ?? "?";
}

/** ID undangan terbaru peserta `i` pesanan ini. */
function undanganTerbaru(i: number): string {
  return sql(
    E2E.dbSuperuser(),
    `SELECT id::text FROM app.corporate_invitation
      WHERE corporate_order_id = :'pesanan'::uuid AND corporate_participant_id = :'peserta'::uuid
      ORDER BY created_at DESC, id DESC LIMIT 1`,
    { pesanan: idPesanan, peserta: grup.peserta[i] ?? "" },
  );
}

/**
 * Hasil satu percobaan kirim pekerja email (worker.rs `send_job`), diperankan fixture atas undangan Menunggu dikirim
 * (versi 1): `sent` = hash token tercatat lalu status Terkirim versi 2; `send_failed` = percobaan terakhir gagal dengan
 * alasan `delivery_failed` (KEPUTUSAN-1646). Token mentah hanya di memori proses test.
 */
function perankanPekerja(i: number, hasil: "sent" | "send_failed"): void {
  const inv = undanganTerbaru(i);
  if (hasil === "sent") {
    const t = randomBytes(32).toString("base64url");
    token.set(i, t);
    sql(
      E2E.dbSuperuser(),
      `BEGIN;
       INSERT INTO app.corporate_invitation_token (id, created_at, corporate_invitation_id, corporate_client_id, token_hash)
         SELECT :'id_token'::uuid, now(), id, corporate_client_id, decode(:'hash', 'hex') FROM app.corporate_invitation WHERE id = :'inv'::uuid;
       INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, from_status, to_status, actor_type, correlation_id)
         VALUES (:'id_event'::uuid, :'inv'::uuid, 2, 'queued', 'sent', 'system', :'korelasi'::uuid);
       UPDATE app.corporate_invitation_state SET status = 'sent', version = 2, updated_at = now() WHERE corporate_invitation_id = :'inv'::uuid;
       COMMIT;`,
      { inv, hash: createHash("sha256").update(t).digest("hex"), id_token: uuidv7(), id_event: uuidv7(), korelasi: uuidv7() },
    );
    return;
  }
  sql(
    E2E.dbSuperuser(),
    `BEGIN;
     INSERT INTO app.corporate_invitation_status_event
         (id, corporate_invitation_id, version, from_status, to_status, reason_code, actor_type, correlation_id)
       VALUES (:'id_event'::uuid, :'inv'::uuid, 2, 'queued', 'send_failed', 'delivery_failed', 'system', :'korelasi'::uuid);
     UPDATE app.corporate_invitation_state SET status = 'send_failed', version = 2, updated_at = now() WHERE corporate_invitation_id = :'inv'::uuid;
     COMMIT;`,
    { inv, id_event: uuidv7(), korelasi: uuidv7() },
  );
}

/** Undangan sistem peserta `i` yang terkirim 4 hari lalu dan berakhir kemarin tanpa jawaban ("Kedaluwarsa" diturunkan API). */
function undanganKedaluwarsa(i: number): void {
  sql(
    E2E.dbSuperuser(),
    `BEGIN;
     INSERT INTO app.corporate_invitation (id, created_at, created_by, corporate_client_id, corporate_order_id, corporate_participant_id, expires_at)
       SELECT :'inv'::uuid, now() - interval '4 days', NULL, corporate_client_id, corporate_order_id, corporate_participant_id,
              now() - interval '1 day'
         FROM app.corporate_order_participant
        WHERE corporate_order_id = :'pesanan'::uuid AND corporate_participant_id = :'peserta'::uuid;
     INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, from_status, to_status, actor_type, correlation_id, created_at)
       VALUES (:'ev1'::uuid, :'inv'::uuid, 1, NULL, 'queued', 'system', :'kor1'::uuid, now() - interval '4 days');
     INSERT INTO app.corporate_invitation_state (corporate_invitation_id, status, version, corporate_client_id, corporate_order_id, corporate_participant_id)
       SELECT id, 'queued', 1, corporate_client_id, corporate_order_id, corporate_participant_id FROM app.corporate_invitation WHERE id = :'inv'::uuid;
     INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, from_status, to_status, actor_type, correlation_id, created_at)
       VALUES (:'ev2'::uuid, :'inv'::uuid, 2, 'queued', 'sent', 'system', :'kor2'::uuid, now() - interval '4 days');
     UPDATE app.corporate_invitation_state SET status = 'sent', version = 2, updated_at = now() WHERE corporate_invitation_id = :'inv'::uuid;
     COMMIT;`,
    { inv: uuidv7(), pesanan: idPesanan, peserta: grup.peserta[i] ?? "", ev1: uuidv7(), ev2: uuidv7(), kor1: uuidv7(), kor2: uuidv7() },
  );
}

/** Baris tabel "Peserta pesanan" HR perusahaan A untuk peserta `i`. */
function baris(i: number) {
  return halamanA.getByRole("table", { name: "Peserta pesanan" }).getByRole("row").filter({ hasText: nama(i) });
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(1_800_000);
  pasangTarifPpn(1_000);
  paket = buatPaket({ awalan: "Undangan", hargaRekanan: 10_010, marginBp: 1_000, min: 1, maks: 50, onsite: false });
  const verifikator = await buatAdmin("verifikator-undangan", ["verifier"]);
  const vp = await konteksBaru(browser);
  await masuk(vp, E2E.backoffice(), verifikator.akun);
  const a = await perusahaanAktif(browser, vp, "U");
  perusahaanA = a.data;
  halamanA = a.halaman;
  const b = await perusahaanAktif(browser, vp, "V");
  halamanB = b.halaman;
  idKlienA = sql(E2E.dbSuperuser(), "SELECT id::text FROM app.corporate_client WHERE nib = :'nib' AND deleted_at IS NULL", {
    nib: perusahaanA.nib,
  });

  // Dua peserta punya akun pasien lewat alur yang sama dengan aplikasi (daftar, aktivasi, login PKCE; lib/pasien.ts).
  ani = await pasienAktif(await konteksBaru(browser), "undangan-ani", nama(ANI));
  penerimaAni = await penerimaPemilik(ani.token.access, nama(ANI));
  bayu = await pasienAktif(await konteksBaru(browser), "undangan-bayu", nama(BAYU));
  await penerimaPemilik(bayu.token.access, nama(BAYU));

  // Grup lima peserta; email Ani dan Bayu = email akun pasiennya (snapshot pesanan menyalinnya saat konfirmasi).
  grup = buatGrupPeserta(perusahaanA.nib, perusahaanA.emailHr, "Undangan E2E", NAMA.length);
  for (const [i, id] of grup.peserta.entries()) {
    const email = i === ANI ? ani.akun.email : i === BAYU ? bayu.akun.email : "";
    sql(
      E2E.dbSuperuser(),
      "UPDATE app.corporate_participant SET full_name = :'nama', email = COALESCE(NULLIF(:'email', ''), email) WHERE id = :'id'::uuid",
      { nama: nama(i), email, id },
    );
  }

  // Pesanan lewat API yang sama dengan wizard (korporat-pesan PS-8), lalu Lunas lewat fixture transisi sistem
  // (pelunasan sungguhan diuji di korporat-pelaksanaan dan backoffice-mutasi).
  const pratinjau = await bff(halamanA, "POST", "/v1/corporate/order-participant-previews", {
    catalog_item_id: paket.idPaket,
    participant_group_ids: [grup.id],
    limit: 50,
  });
  expect(pratinjau.status, pratinjau.teks).toBe(200);
  const isian = {
    catalog_item_id: paket.idPaket,
    location_kind: "partner_site",
    participant_group_ids: [grup.id],
    participant_set_version: (JSON.parse(pratinjau.teks) as { data: { participant_set_version: string } }).data.participant_set_version,
  };
  const ringkasan = await bff(halamanA, "POST", "/v1/corporate/order-quotes", isian);
  expect(ringkasan.status, ringkasan.teks).toBe(200);
  const q = (JSON.parse(ringkasan.teks) as { data: { quote_id: string; quote_version: number } }).data;
  const dibuat = await bff(halamanA, "POST", "/v1/corporate/orders", { ...isian, quote_id: q.quote_id, quote_version: q.quote_version });
  expect(dibuat.status, dibuat.teks).toBe(201);
  idPesanan = (JSON.parse(dibuat.teks) as { data: { corporate_order_id: string } }).data.corporate_order_id;
  sql(
    E2E.dbSuperuser(),
    `BEGIN;
     INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES (uuidv7(), :'pesanan'::uuid, 2, 'awaiting_payment', 'paid_awaiting_schedule', 'system', uuidv7());
     UPDATE app.corporate_order_state SET status = 'paid_awaiting_schedule', version = 2, updated_at = now() WHERE corporate_order_id = :'pesanan'::uuid;
     COMMIT;`,
    { pesanan: idPesanan },
  );
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("UN-1: HR mengirim undangan dari tab Peserta; hasil kirim per peserta: Terkirim dengan batas berlaku, Gagal kirim dan Kedaluwarsa dengan Kirim ulang; satu undangan hidup per peserta (US-1908 AC1, AC1b, AC7)", async () => {
  test.setTimeout(180_000);
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}/peserta`);
  const tabel = halamanA.getByRole("table", { name: "Peserta pesanan" });
  await expect(tabel.locator("tbody tr")).toHaveCount(NAMA.length);
  for (const i of [ANI, BAYU, CITRA, DEWI]) {
    await baris(i).getByRole("button", { name: `Kirim undangan untuk ${nama(i)}` }).click();
    await expect(halamanA.getByText(`Undangan untuk ${nama(i)} segera dikirim ke email peserta.`)).toBeVisible();
    await expect(baris(i)).toContainText("Menunggu dikirim");
  }
  // Pekerja email (diperankan): tiga terkirim, satu gagal; Eko punya undangan sistem lama yang lewat batas berlaku.
  for (const i of [ANI, BAYU, CITRA]) perankanPekerja(i, "sent");
  perankanPekerja(DEWI, "send_failed");
  undanganKedaluwarsa(EKO);

  await halamanA.reload();
  for (const i of [ANI, BAYU, CITRA]) {
    await expect(baris(i)).toContainText("Terkirim");
    await expect(baris(i)).toContainText(/Berlaku sampai \d/);
    await expect(baris(i).getByRole("button", { name: `Kirim ulang untuk ${nama(i)}` })).toBeVisible();
  }
  await expect(baris(DEWI)).toContainText("Gagal kirim");
  await expect(baris(DEWI)).toContainText("Email tidak dapat dikirim");
  await expect(baris(DEWI).getByRole("button", { name: `Kirim ulang untuk ${nama(DEWI)}` })).toBeVisible();
  await expect(baris(EKO)).toContainText("Kedaluwarsa");
  await expect(baris(EKO)).toContainText("Belum dijawab sampai batas berlaku");
  await expect(baris(EKO).getByRole("button", { name: `Kirim ulang untuk ${nama(EKO)}` })).toBeVisible();
  // AC1b: undangan hidup (menunggu dikirim atau terkirim) paling banyak satu per peserta pesanan.
  expect(
    sql(
      E2E.dbSuperuser(),
      `SELECT count(*) || ':' || count(DISTINCT corporate_participant_id) FROM app.corporate_invitation_state
        WHERE corporate_order_id = :'pesanan'::uuid AND status IN ('queued','sent')`,
      { pesanan: idPesanan },
    ),
  ).toBe("4:4");
});

test("UN-2: peserta menerima dengan akun beremail sama; HR melihat Diterima tanpa tombol dan tanpa data akun pasien (US-1908 AC3, AC8)", async () => {
  const r = await apiPasien("POST", "/patient/v1/corporate-invitation-acceptances", ani.token.access, { token: token.get(ANI) });
  expect(r.status, r.teks).toBe(200);

  await halamanA.reload();
  await expect(baris(ANI)).toContainText("Diterima");
  await expect(baris(ANI)).toContainText("Akun peserta sudah tertaut");
  await expect(baris(ANI).getByRole("button")).toHaveCount(0);

  // AC8: respons HR hanya status undangan; tanpa ID akun, ID penerima layanan, atau email akun pasien.
  const api = await bff(halamanA, "GET", `/v1/corporate/orders/${idPesanan}/participants`);
  expect(api.status).toBe(200);
  const butir = (JSON.parse(api.teks) as { data: { items: { invitation: Record<string, unknown> }[] } }).data.items;
  expect(butir).toHaveLength(NAMA.length);
  for (const b of butir) expect(Object.keys(b.invitation).sort()).toEqual(["expires_at", "invited_at", "resend_available", "status"]);
  for (const rahasia of [ani.accountId, penerimaAni, ani.akun.email, bayu.accountId, bayu.akun.email]) {
    expect(api.teks.includes(rahasia), "data akun pasien di respons HR").toBe(false);
  }
  expect(await halamanA.locator("main").innerText()).not.toContain(ani.akun.email);
});

test("UN-3: peserta menolak; HR melihat Ditolak tanpa alasan dan tanpa penautan (US-1908 AC6, AC8)", async () => {
  const r = await apiPasien("POST", "/patient/v1/corporate-invitation-declines", bayu.token.access, { token: token.get(BAYU) });
  expect(r.status, r.teks).toBe(200);
  await halamanA.reload();
  await expect(baris(BAYU)).toContainText("Ditolak");
  await expect(baris(BAYU)).toContainText("Peserta menolak undangan");
  await expect(baris(BAYU)).not.toContainText(/alasan/i);
  await cuplik(halamanA, "un-03-status-undangan");
});

test("UN-4: tautan peserta lain ditolak 3137 tanpa penautan; tautan terpakai, sudah ditolak, dan tidak dikenal ditolak 3136 seragam tanpa nama perusahaan (US-1908 AC4, AC5)", async () => {
  // Akun Ani membuka tautan Citra (email undangan berbeda): ditolak, Citra tetap Terkirim untuk HR.
  for (const jalur of ["/patient/v1/corporate-invitation-previews", "/patient/v1/corporate-invitation-acceptances"]) {
    const r = await apiPasien("POST", jalur, ani.token.access, { token: token.get(CITRA) });
    expect(r.status, jalur).toBe(409);
    expect(rc(r.teks), jalur).toBe(RC_EMAIL_BERBEDA);
    expect(r.teks).not.toContain(perusahaanA.namaBadan);
  }
  // Tautan Ani sudah dipakai, tautan Bayu sudah ditolak, tautan acak: kode dan badan sama (selain ID korelasi).
  const tolak: string[] = [];
  for (const [akses, t] of [
    [ani.token.access, token.get(ANI) ?? ""],
    [bayu.token.access, token.get(BAYU) ?? ""],
    [ani.token.access, randomBytes(32).toString("base64url")],
  ] as const) {
    const r = await apiPasien("POST", "/patient/v1/corporate-invitation-acceptances", akses, { token: t });
    expect(r.status).toBe(409);
    expect(rc(r.teks)).toBe(RC_TIDAK_BERLAKU);
    expect(r.teks).not.toContain(perusahaanA.namaBadan);
    expect(r.teks).not.toContain(paket.namaLayanan);
    tolak.push(tanpaKorelasi(r.teks));
  }
  expect(new Set(tolak).size).toBe(1);

  await halamanA.reload();
  await expect(baris(CITRA)).toContainText("Terkirim");
  await expect(baris(BAYU)).toContainText("Ditolak");
  // Satu penautan untuk pesanan ini (Ani); penolakan tidak menautkan.
  expect(
    sql(
      E2E.dbSuperuser(),
      `SELECT string_agg(r.decision || ':' || (r.care_recipient_id IS NOT NULL)::text, ',' ORDER BY r.decision)
         FROM app.corporate_invitation_response r JOIN app.corporate_invitation i ON i.id = r.corporate_invitation_id
        WHERE i.corporate_order_id = :'pesanan'::uuid`,
      { pesanan: idPesanan },
    ),
  ).toBe("accepted:true,declined:false");
});

test("UN-5: HR mengirim ulang undangan yang gagal kirim; HR perusahaan lain mendapat 404 sama dengan pesanan yang tidak ada (US-1908 AC7, AC8; US-1904 AC3)", async () => {
  await baris(DEWI).getByRole("button", { name: `Kirim ulang untuk ${nama(DEWI)}` }).click();
  await expect(halamanA.getByText("Tautan undangan sebelumnya tidak berlaku lagi.", { exact: false })).toBeVisible();
  await expect(baris(DEWI)).toContainText("Menunggu dikirim");
  await expect(baris(DEWI).getByRole("button")).toHaveCount(0);

  const lain = await bff(halamanB, "GET", `/v1/corporate/orders/${idPesanan}/participants`);
  const tidakAda = await bff(halamanB, "GET", "/v1/corporate/orders/00000000-0000-7000-8000-000000000000/participants");
  expect(lain.status).toBe(404);
  expect(rc(lain.teks)).toBe(rc(tidakAda.teks));
  expect(lain.teks).not.toContain(nama(ANI));
  const kirimLain = await bff(halamanB, "POST", `/v1/corporate/orders/${idPesanan}/participants/${grup.peserta[CITRA] ?? ""}/invitation-resends`);
  expect(kirimLain.status).toBe(404);
  await halamanB.goto(`${E2E.korporat()}/pesanan/${idPesanan}/peserta`);
  await expect(halamanB.getByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeVisible();
  await expect(halamanB.getByText(nama(ANI))).toHaveCount(0);
});

test("UN-6: audit bertenant perusahaan A: E-18 kirim oleh HR, E-13 terima, tolak, dan penolakan email berbeda; tanpa email dan nama peserta (US-1908; ADR-005)", async () => {
  await tungguRelayAudit();
  const hitung = (kode: string, aksi: string, hasil: string): number =>
    Number(
      sqlAudit(
        `SELECT count(*) FROM audit.audit_event
          WHERE event_code = :'kode' AND action_name = :'aksi' AND outcome = :'hasil' AND tenant_id = :'tenant'`,
        { kode, aksi, hasil, tenant: idKlienA },
      ),
    );
  // Empat kiriman pertama + satu kirim ulang Dewi oleh HR.
  expect(hitung("e_18", "corporate_invitation_resent", "success")).toBe(5);
  expect(hitung("e_13", "corporate_invitation_accepted", "success")).toBe(1);
  expect(hitung("e_13", "corporate_invitation_declined", "success")).toBe(1);
  // Pratinjau + terima dengan tautan Citra oleh akun Ani (email berbeda).
  expect(hitung("e_13", "corporate_invitation_answer_refused", "failure")).toBe(2);
  const isiAudit = sqlAudit(
    "SELECT coalesce(string_agg(to_jsonb(e)::text, E'\\n'), '') FROM audit.audit_event e WHERE tenant_id = :'tenant'",
    { tenant: idKlienA },
  );
  for (const s of [ani.akun.email, bayu.akun.email, ...NAMA]) expect(isiAudit.includes(s), `${s} muncul di audit`).toBe(false);
});

test("UN-7: tautan yang sudah terkirim tidak berlaku lagi sesudah baris snapshot peserta dihapus: 3136 seragam dengan token tidak dikenal, tanpa penautan dan tanpa audit (TD-2182, KEPUTUSAN-3263)", async () => {
  // Baris snapshot Citra dihapus (diperankan fixture superuser seperti pekerja privasi; rs_app tanpa UPDATE). Email
  // snapshot sengaja dibiarkan: server sendiri yang wajib tidak memakainya.
  sql(
    E2E.dbSuperuser(),
    `UPDATE app.corporate_order_participant SET deleted_at = now(), delete_reason = 'Uji E2E hapus'
      WHERE corporate_order_id = :'pesanan'::uuid AND corporate_participant_id = :'peserta'::uuid`,
    { pesanan: idPesanan, peserta: grup.peserta[CITRA] ?? "" },
  );
  const invCitra = undanganTerbaru(CITRA);
  for (const jalur of [
    "/patient/v1/corporate-invitation-previews",
    "/patient/v1/corporate-invitation-acceptances",
    "/patient/v1/corporate-invitation-declines",
  ]) {
    const acak = await apiPasien("POST", jalur, bayu.token.access, { token: randomBytes(32).toString("base64url") });
    // Akun Ani (sebelumnya 3137 email berbeda di UN-4) kini mendapat 3136 yang sama persis dengan token tidak dikenal.
    const r = await apiPasien("POST", jalur, ani.token.access, { token: token.get(CITRA) });
    expect(r.status, jalur).toBe(409);
    expect(rc(r.teks), jalur).toBe(RC_TIDAK_BERLAKU);
    expect(tanpaKorelasi(r.teks), jalur).toBe(tanpaKorelasi(acak.teks));
    expect(r.teks).not.toContain(perusahaanA.namaBadan);
    expect(r.teks).not.toContain(paket.namaLayanan);
  }
  // Tanpa jawaban, penautan, atau perubahan status undangan Citra.
  expect(
    sql(
      E2E.dbSuperuser(),
      `SELECT (SELECT status FROM app.corporate_invitation_state WHERE corporate_invitation_id = :'inv'::uuid) || ':' ||
              (SELECT count(*) FROM app.corporate_invitation_response WHERE corporate_invitation_id = :'inv'::uuid)`,
      { inv: invCitra },
    ),
  ).toBe("sent:0");
  await tungguRelayAudit();
  // Tetap dua penolakan email berbeda dari UN-4: tautan peserta yang dihapus tidak menghasilkan E-13 gagal.
  expect(
    sqlAudit(
      `SELECT count(*) FROM audit.audit_event
        WHERE event_code = 'e_13' AND action_name = 'corporate_invitation_answer_refused' AND tenant_id = :'tenant'`,
      { tenant: idKlienA },
    ),
  ).toBe("2");
});
