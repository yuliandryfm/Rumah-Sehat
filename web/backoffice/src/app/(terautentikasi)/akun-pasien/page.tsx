import { PanelAkunPasien } from "../../../komponen/akun-pasien/PanelAkunPasien.tsx";
import { profilSesi } from "../../../lib/server/profil.ts";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/**
 * Akun pasien (US-207). Sub-peran dari profil `GET /backoffice/v1/me` (token di server) menentukan apakah atur ulang
 * verifikasi WhatsApp ditawarkan (hanya Layanan Pelanggan, AC5); otorisasi tetap di API Rust.
 */
export default async function HalamanAkunPasien() {
  const { csrfToken, sesi } = await wajibSesi();
  const profil = await profilSesi(sesi);
  return <PanelAkunPasien csrfToken={csrfToken} layananPelanggan={profil?.subPeran.includes("Layanan Pelanggan") ?? false} />;
}
