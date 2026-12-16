import { Alert } from "@rs/ui";

/**
 * Batas laporan rekonsiliasi yang belum tersedia, dari penanda server (US-1924): pencocokan dengan jurnal menunggu
 * posting jurnal pelunasan korporat; perbandingan laporan split menunggu sumber laporan payment gateway (PT-36). Tanpa
 * menyebut proses yang belum ditetapkan.
 */
export function BatasRekonsiliasi({ jurnal, split }: { readonly jurnal: boolean; readonly split: boolean }) {
  if (jurnal && split) return null;
  return (
    <Alert variant="info" title="Belum termasuk di laporan ini">
      <ul>
        {jurnal ? null : <li>Pencocokan pelunasan dengan jurnal: jurnal pelunasan invoice korporat belum dicatat otomatis.</li>}
        {split ? null : <li>Perbandingan laporan pembagian dana (split) ke klinik: sumber laporan dari payment gateway belum ditetapkan.</li>}
      </ul>
    </Alert>
  );
}
