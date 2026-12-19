// Alamat dan kredensial uji dari scripts/e2e-korporat.sh (KHUSUS E2E). Semua nilai sintetis sekali pakai; tidak
// pernah dicetak. Test GAGAL bila dijalankan tanpa skrip itu, tidak dilewati diam-diam.

function wajib(nama: string): string {
  const v = process.env[nama];
  if (v === undefined || v === "") {
    throw new Error(`${nama} tidak diset: jalankan lewat \`bash scripts/e2e-korporat.sh\``);
  }
  return v;
}

export const E2E = {
  korporat: (): string => wajib("E2E_KORPORAT"),
  backoffice: (): string => wajib("E2E_BACKOFFICE"),
  situs: (): string => wajib("E2E_SITUS"),
  /** Alamat member area https sintetis yang dipasang di situs (situs produksi hanya merender tautan https). */
  situsKorporatUrl: (): string => wajib("E2E_SITUS_KORPORAT_URL"),
  api: (): string => wajib("E2E_API"),
  keycloak: (): string => wajib("E2E_KEYCLOAK"),
  /** Redirect URI klien publik `rs-pasien-mobile` (skema aplikasi sintetis; realm `pasien`, PKCE S256). */
  pasienRedirect: (): string => wajib("E2E_PASIEN_REDIRECT"),
  direktoriEmail: (): string => wajib("E2E_MAIL_DIR"),
  /**
   * Kode tetap otp-relay pengirim `static` (realm `korporat`, TD-200/TD-189): acak per run, 6 karakter A-Z0-9 dengan
   * sedikitnya satu huruf (kode murni angka bisa kebetulan muncul di audit dan menggagalkan E2E-8 secara palsu, review
   * kode F1-T110 L2), hanya di memori proses test. Pengirim `static` hanya berjalan dengan DEPLOY_ENV=local (ADR-032
   * butir 4).
   */
  kodeWa: (): string => wajib("E2E_OTP_CODE"),
  /** Mode faktor WhatsApp stack E2E (ADR-037): `outbound` (bawaan, kode tetap) atau `reverse` (simulator pesan masuk). */
  modeWa: (): string => process.env["E2E_WA_MODE"] ?? "outbound",
  direktoriKerja: (): string => wajib("E2E_KERJA"),
  kcAdmin: (): { user: string; password: string } => ({
    user: wajib("E2E_KC_ADMIN_USER"),
    password: wajib("E2E_KC_ADMIN_PASSWORD"),
  }),
  /** Superuser database aplikasi: hanya penyiapan fixture admin dan pemeriksaan outbox (bukan hak runtime). */
  dbSuperuser: (): string => wajib("E2E_DB_SU_URL"),
  /** Login relay audit (rs_audit_relay): hanya menghitung sisa outbox sebelum pemeriksaan audit. */
  dbRelay: (): string => wajib("E2E_DB_RELAY_URL"),
  /** Pembaca database audit (login rs_audit_verifier_login): pemeriksaan isi event. */
  dbAudit: (): string => wajib("E2E_DB_AUDIT_URL"),
} as const;
