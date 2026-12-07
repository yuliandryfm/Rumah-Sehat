import { BrandLogo } from "@rs/ui";
import type { Metadata } from "next";
import { BatalPemulihan } from "../../../../komponen/bantuan-akses/BatalPemulihan.tsx";

/**
 * `referrer: "no-referrer"` = `<meta name="referrer" content="no-referrer">` khusus halaman ini, lapis tambahan di
 * atas `Referrer-Policy` global (fragmen sudah dibuang dari Referer, W3C Referrer Policy §8.4 SRC-1742; review
 * keamanan S-05).
 */
export const metadata: Metadata = { title: "Batalkan permintaan pemulihan akses", referrer: "no-referrer" };

/**
 * Tautan "Bukan saya, batalkan" dari email pemberitahuan pemulihan akses (A32-T15 bagian P4; ADR-032 butir 7.3 Masa
 * tunggu langkah 1). Bentuk tautan `https://<host korporat>/bantuan-akses/batal#t=<token>` (KEPUTUSAN-1006,
 * disepakati dengan A32-T14 yang menyusun email). Halaman publik: tanpa `wajibSesi`, tanpa cookie.
 */
export default function HalamanBatalPemulihan() {
  return (
    <div className="kp-publik">
      <a className="kp-skip" href="#isi">
        Lewati ke isi
      </a>
      <header className="kp-top">
        <span className="kp-logo">
          <BrandLogo className="kp-logo__lambang" />
          <span>Ruang Sehat &middot; Bantuan akses</span>
        </span>
      </header>
      <main id="isi" tabIndex={-1} className="kp-main">
        <BatalPemulihan />
      </main>
    </div>
  );
}
