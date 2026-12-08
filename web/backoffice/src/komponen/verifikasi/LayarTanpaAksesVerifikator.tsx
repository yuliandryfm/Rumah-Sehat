import { Alert } from "@rs/ui";
import { Halaman } from "../Halaman.tsx";

/** API menjawab 403 untuk akun tanpa sub-peran Verifikator (US-201 AC6): tidak ada data yang ditampilkan. */
export function LayarTanpaAksesVerifikator() {
  return (
    <Halaman judul="Antrean verifikasi identitas">
      <Alert variant="warning" title="Tidak ada akses">
        Akun Anda tidak memiliki sub-peran Verifikator untuk memeriksa dokumen identitas.
      </Alert>
    </Halaman>
  );
}
