import { Alert } from "@rs/ui";

/** API menjawab 403 untuk akun tanpa sub-peran Layanan Pelanggan (US-1104): tidak ada data yang ditampilkan. */
export function LayarTanpaAksesKeluhan() {
  return (
    <>
      <h1>Keluhan pasien</h1>
      <Alert variant="warning" title="Tidak ada akses">
        Akun Anda tidak memiliki sub-peran Layanan Pelanggan untuk mengelola keluhan pasien.
      </Alert>
    </>
  );
}
