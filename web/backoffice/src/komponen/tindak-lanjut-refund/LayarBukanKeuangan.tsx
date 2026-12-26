import { Alert } from "@rs/ui";
import { Halaman } from "../Halaman.tsx";

/**
 * Halaman tindak lanjut refund dan kewajiban rekanan dibuka akun selain Keuangan (pola LayarTanpaAksesAudit): server
 * Next.js tidak merender layar data dan browser tidak memanggil API; API Rust tetap menolak `403` bila dipanggil.
 */
export function LayarBukanKeuangan({ judul }: { readonly judul: string }) {
  return (
    <Halaman judul={judul} remah={<span>Keuangan</span>}>
      <Alert variant="warning" title="Tidak ada akses">
        Menu ini hanya untuk sub-peran Keuangan.
      </Alert>
    </Halaman>
  );
}
