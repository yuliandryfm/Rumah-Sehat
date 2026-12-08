import { Alert } from "@rs/ui";
import { Halaman } from "../Halaman.tsx";

/** Layar "Tidak ada akses" (wireframe C14): API menjawab 403 untuk akun tanpa sub-peran Konten. */
export function LayarTanpaAkses() {
  return (
    <Halaman judul="Konten">
      <Alert variant="warning" title="Tidak ada akses">
        Akun Anda tidak memiliki sub-peran Konten untuk membuat, mengubah, atau menayangkan konten.
      </Alert>
    </Halaman>
  );
}
