import Link from "next/link";
import { RUTE_DAFTAR_GRUP } from "../../lib/grup/model.ts";
import { RUTE_DAFTAR_PESERTA } from "../../lib/peserta/model.ts";

/**
 * Tab di dalam menu Peserta (CR-051 P3, rekomendasi desain disetujui): "Semua peserta" dan "Grup". Bukan menu samping
 * baru: grup hanya cara mengelompokkan peserta. Tautan biasa dengan `aria-current="page"` pada tab aktif. Di ponsel
 * (< 600 px) bilah selebar layar dengan dua kolom sama lebar, pola tab detail pesanan (KEPUTUSAN-2920, TD-1841).
 */
export function TabPeserta({ aktif }: { readonly aktif: "peserta" | "grup" }) {
  const tab = (kunci: "peserta" | "grup", label: string, href: string) => (
    <Link href={href} prefetch={false} className="kp-tab" {...(aktif === kunci ? { "aria-current": "page" as const } : {})}>
      {label}
    </Link>
  );
  return (
    <nav className="kp-tab-bar kp-tab-bar--dua" aria-label="Bagian Peserta">
      {tab("peserta", "Semua peserta", RUTE_DAFTAR_PESERTA)}
      {tab("grup", "Grup", RUTE_DAFTAR_GRUP)}
    </nav>
  );
}
