import type { Metadata } from "next";
import { LayarStatus } from "../../../komponen/LayarStatus.tsx";

export const metadata: Metadata = { title: "Sesi berakhir" };

/**
 * Tujuan tata letak terautentikasi saat API Rust menolak sesi (401: sesi dicabut atau akun nonaktif; TD-89(a),
 * KEPUTUSAN-621). Sesi BFF sudah dihapus sebelum pengalihan. Halaman statis di luar grup terautentikasi dan TIDAK
 * memulai login otomatis (masuk lagi hanya lewat tombol), supaya tidak ada putaran pengalihan walau sesi SSO
 * Keycloak masih aktif. Teks sama dengan pesan 401 di klien backoffice.
 */
export default function SesiBerakhir() {
  return (
    <LayarStatus judul="Sesi berakhir">
      <p>Sesi Anda berakhir. Masuk lagi untuk melanjutkan.</p>
      <a className="rs-btn rs-btn--primary" href="/auth/login">
        Masuk lagi
      </a>
    </LayarStatus>
  );
}
