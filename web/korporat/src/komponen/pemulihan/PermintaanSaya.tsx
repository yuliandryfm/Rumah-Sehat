"use client";

import { Alert, Badge, Button } from "@rs/ui";
import { useEffect, useRef, useState } from "react";
import type { Gagal } from "../../lib/hr/klien.ts";
import type { KlienPemulihan, PermintaanSaya as Permintaan } from "../../lib/pemulihan/klien.ts";
import { LABEL_STATUS_PEMULIHAN, TEKS } from "../../lib/pemulihan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";

export interface PermintaanSayaProps {
  readonly permintaan: Permintaan;
  readonly api: KlienPemulihan;
  /** Dipanggil sesudah 200 (pesan sukses) atau galat (pemanggil yang menampilkan). */
  readonly onSelesai: (hasil: { readonly ok: true; readonly pesan: string } | Gagal) => void;
}

/**
 * Permintaan pemulihan atas akun pemanggil (banner pemilik K-02 dan bagian "Permintaan atas akun Anda", rancangan
 * §3.3, R2.6): waktu dibuat dan status, lalu "Batalkan permintaan" membuka panel sebaris (fokus pindah ke panel dan
 * kembali ke pemicu saat dibatalkan). Pembatalan pemilik tidak memerlukan login ulang (`POST .../cancel`).
 */
export function PermintaanSaya({ permintaan, api, onSelesai }: PermintaanSayaProps) {
  const [panel, setPanel] = useState(false);
  const [sibuk, setSibuk] = useState(false);
  const refPanel = useRef<HTMLDivElement>(null);
  const pemicu = useRef<HTMLElement | null>(null);
  const st = LABEL_STATUS_PEMULIHAN[permintaan.status];
  const idJudul = `judul-batal-milik-${permintaan.request_id}`;

  useEffect(() => {
    if (panel) refPanel.current?.focus();
  }, [panel]);

  const tutup = () => {
    setPanel(false);
    pemicu.current?.focus();
  };
  const batalkan = async () => {
    setSibuk(true);
    const h = await api.batalkan(permintaan.request_id);
    setSibuk(false);
    setPanel(false);
    onSelesai(h.ok ? { ok: true, pesan: TEKS.permintaanDibatalkan } : h);
  };

  return (
    <div className="kp-pemulihan-milik">
      <Alert variant="warning" title={TEKS.bannerPemilik}>
        <p>
          Dibuat {formatWib(permintaan.created_at)}. Status: <Badge tone={st.tone}>{st.label}</Badge>
        </p>
        <p>{TEKS.saranPemilik}</p>
      </Alert>
      <div className="kp-baris-aksi">
        <Button
          variant="secondary"
          aria-expanded={panel}
          onClick={(e) => {
            pemicu.current = e.currentTarget;
            setPanel(true);
          }}
        >
          {TEKS.batalkanPermintaan}
        </Button>
      </div>
      {panel ? (
        <div ref={refPanel} tabIndex={-1} role="group" aria-labelledby={idJudul} className="kp-konfirmasi">
          {/* Bukan heading: banner tampil di atas judul halaman (urutan heading tetap benar di semua halaman). */}
          <p id={idJudul}>
            <strong>{TEKS.judulPanelBatal}</strong>
          </p>
          <div className="kp-baris-aksi">
            <Button variant="secondary" onClick={tutup} disabled={sibuk}>
              Batal
            </Button>
            <Button variant="destructive" loading={sibuk} loadingLabel="Membatalkan..." onClick={() => void batalkan()}>
              {TEKS.yaBatalkan}
            </Button>
          </div>
        </div>
      ) : null}
    </div>
  );
}
