"use client";

import { Badge, Button } from "@rs/ui";
import type { ReactNode } from "react";
import type { PermintaanRekan } from "../../lib/pemulihan/klien.ts";
import { ALASAN_KONFIRMASI_TIDAK_TERSEDIA, LABEL_STATUS_PEMULIHAN, TEKS, dapatDikonfirmasi } from "../../lib/pemulihan/model.ts";
import type { JawabanRekan } from "../../lib/pemulihan/niat.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";

export type AksiKartu = JawabanRekan | "batal";

export interface KartuRekanProps {
  readonly permintaan: PermintaanRekan;
  /** `menunggu` = belum dijawab pemanggil (Tolak/Konfirmasi); `dikonfirmasi` = sudah ia konfirmasi (Batalkan). */
  readonly mode: "menunggu" | "dikonfirmasi";
  readonly onAksi: (aksi: AksiKartu, pemicu: HTMLElement) => void;
  /** Panel sebaris yang sedang terbuka untuk kartu ini (konfirmasi, tolak, batal, atau masuk ulang). */
  readonly children?: ReactNode;
}

/**
 * Kartu permintaan pemulihan HR lain (rancangan §3.3, K02-4): identitas pemohon dari data akun (`requester`: nama
 * akun atau email tersamar, bukan isian formulir; KEPUTUSAN-950, R2.5), ID, waktu WIB, dan status. Konfirmasi tidak
 * tersedia untuk `verified`/`approved` dengan alasan tertulis; Tolak tetap ada (R2.2, KEPUTUSAN-1070).
 */
export function KartuRekan({ permintaan, mode, onAksi, children }: KartuRekanProps) {
  const st = LABEL_STATUS_PEMULIHAN[permintaan.status];
  const id = permintaan.request_id;
  const idNama = `pemohon-${mode}-${id}`;
  const idAlasan = `alasan-konfirmasi-${id}`;
  const bisaKonfirmasi = dapatDikonfirmasi(permintaan.status);
  return (
    <li className="kp-kartu-pemulihan">
      <h3 id={idNama}>{permintaan.requester}</h3>
      <p className="kp-kecil">
        ID {id} &middot; {formatWib(permintaan.created_at)}
      </p>
      <p>
        Status: <Badge tone={st.tone}>{st.label}</Badge>
      </p>
      {mode === "menunggu" ? (
        <>
          {bisaKonfirmasi ? null : (
            <p id={idAlasan} className="kp-kecil">
              {ALASAN_KONFIRMASI_TIDAK_TERSEDIA}
            </p>
          )}
          <div className="kp-baris-aksi">
            <Button variant="secondary" aria-describedby={idNama} onClick={(e) => { onAksi("reject", e.currentTarget); }}>
              {TEKS.tolak}
            </Button>
            <Button
              variant="primary"
              aria-describedby={bisaKonfirmasi ? idNama : `${idNama} ${idAlasan}`}
              disabled={!bisaKonfirmasi}
              onClick={(e) => { onAksi("confirm", e.currentTarget); }}
            >
              {TEKS.konfirmasi}
            </Button>
          </div>
        </>
      ) : (
        <div className="kp-baris-aksi">
          <Button variant="secondary" aria-describedby={idNama} onClick={(e) => { onAksi("batal", e.currentTarget); }}>
            {TEKS.batalkanPermintaan}
          </Button>
        </div>
      )}
      {children}
    </li>
  );
}
