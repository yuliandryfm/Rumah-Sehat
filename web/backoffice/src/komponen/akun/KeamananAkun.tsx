import { Alert, Icon } from "@rs/ui";
import { Halaman } from "../Halaman.tsx";
import type { ProfilAdmin } from "../KerangkaBackoffice.tsx";

/** Hasil kembali dari Keycloak (`account_action`, dipasang BFF dari `kc_action_status`); hanya untuk pesan di layar. */
export type HasilUbahPassword = "success" | "cancelled" | "error";

/**
 * Tautan mulai ubah password (US-103 AC6, KEPUTUSAN-630): BFF membuka required action Keycloak `UPDATE_PASSWORD` untuk
 * subjek sesi aktif; Keycloak meminta password saat ini dan kode autentikator setiap kali (`maxAuthAge(0)`), lalu
 * formulir password baru dengan "keluar dari perangkat lain" tercentang. Navigasi penuh (bukan `Link`): rute BFF.
 */
export const TAUTAN_UBAH_PASSWORD = "/auth/login?action=update-password&return_to=%2Fkeamanan-akun";

/** Nilai `account_action` dari query; selain tepat satu nilai yang dikenal → `null` (tanpa pesan). */
export function hasilDariQuery(nilai: string | string[] | undefined): HasilUbahPassword | null {
  return nilai === "success" || nilai === "cancelled" || nilai === "error" ? nilai : null;
}

function PesanHasil({ hasil }: { hasil: HasilUbahPassword }) {
  if (hasil === "success") {
    return (
      <Alert variant="success" title="Password berhasil diubah">
        Gunakan password baru saat masuk berikutnya. Bila Anda membiarkan pilihan keluar dari perangkat lain tercentang,
        sesi Back Office di perangkat lain sudah diakhiri.
      </Alert>
    );
  }
  if (hasil === "cancelled") {
    return (
      <Alert variant="info" title="Ubah password dibatalkan">
        Password Anda tidak berubah.
      </Alert>
    );
  }
  return (
    <Alert variant="warning" title="Password belum dapat diubah">
      Password Anda tidak berubah. Silakan coba lagi.
    </Alert>
  );
}

/**
 * Halaman Keamanan akun Back Office (US-103 AC6 realm `admin`, F1-T79). Terbuka untuk setiap admin (bukan milik satu
 * aplikasi Back Office, CR-063). Perubahan password sendiri terjadi di Keycloak; halaman ini hanya titik masuk dan
 * pesan hasil.
 */
export function KeamananAkun({ profil, hasil }: { profil: ProfilAdmin | null; hasil: HasilUbahPassword | null }) {
  return (
    <Halaman judul="Keamanan akun" bantu="Kelola password akun Back Office Anda.">
      {hasil === null ? null : <PesanHasil hasil={hasil} />}
      {profil === null ? null : (
        <section className="bo-bagian" aria-labelledby="akun-identitas">
          <h2 id="akun-identitas">Akun</h2>
          <dl className="bo-akun-data">
            <div>
              <dt>Email</dt>
              <dd>{profil.email}</dd>
            </div>
            <div>
              <dt>Sub-peran</dt>
              <dd>{profil.subPeran.length === 0 ? "Belum ada" : profil.subPeran.join(", ")}</dd>
            </div>
          </dl>
        </section>
      )}
      <section className="bo-bagian" aria-labelledby="akun-password">
        <h2 id="akun-password">Password</h2>
        <p className="bo-bantu">Ubah password bila Anda curiga password diketahui orang lain, atau secara berkala.</p>
        <ol className="bo-akun-langkah">
          <li>Masukkan password saat ini dan kode dari aplikasi autentikator untuk membuktikan bahwa ini Anda.</li>
          <li>Buat password baru dan ketik ulang untuk konfirmasi.</li>
          <li>
            Pilihan <b>Keluar dari perangkat lain</b> tercentang secara bawaan. Sesi di perangkat ini tetap berjalan.
          </li>
        </ol>
        <div>
          <a className="rs-btn rs-btn--primary" href={TAUTAN_UBAH_PASSWORD}>
            <Icon name="key" size={18} />
            Ubah password
          </a>
        </div>
      </section>
    </Halaman>
  );
}
