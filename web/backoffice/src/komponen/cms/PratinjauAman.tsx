"use client";

import { useEffect, useState } from "react";
import { dokumenPratinjau, isiPratinjau, SANDBOX_PRATINJAU } from "../../lib/cms/pratinjau.ts";

/**
 * Pratinjau isi konten di `<iframe sandbox>` tanpa `allow-same-origin` (dan tanpa `allow-scripts`):
 * dokumen pratinjau berasal dari origin buram sehingga tidak dapat membaca cookie atau DOM backoffice
 * (US-1802 AC8, ADR-027 butir 5). Dokumen dibangun di `lib/cms/pratinjau.ts` dan dimuat lewat `srcdoc`.
 *
 * TD-662: markup isi dibuat di peramban (`isiPratinjau`, butuh DOM dan `flushSync`), jadi dihitung di microtask
 * sesudah efek, bukan saat render: `flushSync` tidak berjalan di dalam render atau efek React. Sebelum markup pertama
 * siap (dan saat render server) `srcdoc` berisi dokumen dengan judul saja.
 */
export function PratinjauAman({ judul, markdown }: { judul: string; markdown: string }) {
  const [isiHtml, setIsiHtml] = useState("");

  useEffect(() => {
    let batal = false;
    queueMicrotask(() => {
      if (!batal) setIsiHtml(isiPratinjau(markdown));
    });
    return () => {
      batal = true;
    };
  }, [markdown]);

  return (
    <iframe
      title="Pratinjau konten"
      className="bo-pratinjau"
      sandbox={SANDBOX_PRATINJAU}
      referrerPolicy="no-referrer"
      srcDoc={dokumenPratinjau(judul, isiHtml)}
    />
  );
}
