import Link from "next/link";
import { ruteKehadiranPesanan, rutePesanan, rutePesertaPesanan, ruteRingkasanHasilPesanan } from "../../lib/pesanan/model.ts";

type Bagian = "ringkasan" | "peserta" | "kehadiran" | "hasil";

/**
 * Tab detail pesanan (KR-26, CR-051 §6.3): "Ringkasan", "Peserta", "Kehadiran" (US-1912), dan "Ringkasan hasil" (US-1914). Tautan biasa dengan
 * `aria-current="page"` pada tab aktif, pola yang sama dengan tab menu Peserta.
 */
export function TabPesanan({ id, aktif }: { readonly id: string; readonly aktif: Bagian }) {
  const tab = (kunci: Bagian, label: string, href: string) => (
    <Link href={href} prefetch={false} className="kp-tab" {...(aktif === kunci ? { "aria-current": "page" as const } : {})}>
      {label}
    </Link>
  );
  return (
    <nav className="kp-tab-bar kp-tab-bar--empat" aria-label="Bagian pesanan">
      {tab("ringkasan", "Ringkasan", rutePesanan(id))}
      {tab("peserta", "Peserta", rutePesertaPesanan(id))}
      {tab("kehadiran", "Kehadiran", ruteKehadiranPesanan(id))}
      {tab("hasil", "Ringkasan hasil", ruteRingkasanHasilPesanan(id))}
    </nav>
  );
}
