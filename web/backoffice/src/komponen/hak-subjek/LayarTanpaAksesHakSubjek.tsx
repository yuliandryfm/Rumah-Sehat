import { Alert } from "@rs/ui";
import { Halaman } from "../Halaman.tsx";

/** API menjawab 403 untuk akun tanpa sub-peran Petugas PDP (US-1603): tidak ada data yang ditampilkan. */
export function LayarTanpaAksesHakSubjek() {
  return (
    <Halaman judul="Permintaan hak subjek data">
      <Alert variant="warning" title="Tidak ada akses">
        Akun Anda tidak memiliki sub-peran Petugas PDP untuk memproses permintaan hak subjek data.
      </Alert>
    </Halaman>
  );
}
