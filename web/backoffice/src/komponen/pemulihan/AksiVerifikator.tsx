"use client";

import { Button, Checkbox } from "@rs/ui";
import { useId, useRef, useState } from "react";
import type { Gagal, KlienPemulihan } from "../../lib/pemulihan/klien.ts";
import {
  ALASAN_TOLAK,
  LABEL_JALUR,
  aksiVerifikator,
  alasanNonaktifBukti,
  alasanNonaktifSetujui,
  verifikasiDasar,
  type AlasanTolak,
  type DetailPemulihan,
} from "../../lib/pemulihan/model.ts";
import type { Jalankan } from "./AksiLayananPelanggan.tsx";
import { KonfirmasiAksi } from "./KonfirmasiAksi.tsx";
import { TautanBukti } from "./TautanBukti.tsx";

export interface AksiVerifikatorProps {
  readonly detail: DetailPemulihan;
  readonly api: KlienPemulihan;
  readonly sibuk: boolean;
  readonly jalankan: Jalankan;
  readonly onGagal: (g: Gagal) => void;
}

/**
 * Aksi Verifikator (rancangan §3.4, K-15, K-16, wireframe C15-3; ADR-032 7.3 tabel peran dan J3). Untuk verifikasi
 * dasar J3: "Buka bukti kewenangan" lebih dulu di tampilan ini, nama penerima telepon balik tampil di sampingnya,
 * dan kotak kecocokan (tidak tercentang otomatis) wajib sebelum "Setujui" aktif. Pemisahan tugas (verifikasi dasar
 * atau pencatatan oleh pemanggil) membuat "Setujui" nonaktif dengan alasan; server tetap menolak dengan `3117`/`422`.
 * "Tutup sebagai penyalahgunaan" tidak tersedia untuk Disetujui.
 */
export function AksiVerifikator({ detail: d, api, sibuk, jalankan, onGagal }: AksiVerifikatorProps) {
  const id = useId();
  const aksi = aksiVerifikator(d);
  const dasar = verifikasiDasar(d);
  const j3 = dasar?.route === "j3";
  const [buktiDibuka, setBuktiDibuka] = useState(false);
  const [cocok, setCocok] = useState(false);
  const [konfirmasi, setKonfirmasi] = useState<"tolak" | "tutup" | null>(null);
  const [alasanTolak, setAlasanTolak] = useState<AlasanTolak | "">("");
  const [galatTolak, setGalatTolak] = useState<string | null>(null);
  const pemicu = useRef<HTMLDivElement>(null);
  const alasanSetujui = alasanNonaktifSetujui(d, buktiDibuka, cocok);

  const tutupKonfirmasi = (label: string) => {
    pemicu.current?.querySelector<HTMLButtonElement>(`button[data-aksi="${label}"]`)?.focus();
    setKonfirmasi(null);
    setGalatTolak(null);
  };

  if (!aksi.setujui && !aksi.tutup) return null;

  return (
    <div className="bo-form">
      {aksi.setujui && dasar !== null ? (
        <>
          <p>
            Diverifikasi lewat {LABEL_JALUR[dasar.route] ?? dasar.route} oleh Layanan Pelanggan ({dasar.verified_by_me ? "oleh Anda" : "bukan Anda"})
          </p>
          {j3 ? (
            <>
              <p>Penerima telepon balik: {dasar.contact_name ?? "-"}</p>
              {aksi.bukti ? (
                <TautanBukti
                  api={api}
                  requestId={d.request_id}
                  alasanNonaktif={alasanNonaktifBukti(d)}
                  onDibuka={() => { setBuktiDibuka(true); }}
                  onKedaluwarsa={() => { setBuktiDibuka(false); }}
                  onGagal={onGagal}
                />
              ) : null}
              <Checkbox
                label="Nama pada bukti kewenangan cocok dengan penerima telepon balik"
                checked={cocok}
                onChange={(e) => { setCocok(e.target.checked); }}
              />
            </>
          ) : null}
          <p className="bo-bantu">Sesudah disetujui, masa tunggu dimulai. Pemilik akun dan HR lain diberi tahu dan dapat membatalkan.</p>
        </>
      ) : null}
      <div className="bo-aksi" ref={pemicu}>
        {aksi.tutup ? (
          <Button
            variant="destructive"
            data-aksi="tutup"
            onClick={() => {
              setGalatTolak(null);
              setKonfirmasi("tutup");
            }}
          >
            Tutup sebagai penyalahgunaan
          </Button>
        ) : null}
        {aksi.tolak ? (
          <Button
            variant="secondary"
            data-aksi="tolak"
            onClick={() => {
              setGalatTolak(null);
              setKonfirmasi("tolak");
            }}
          >
            Tolak…
          </Button>
        ) : null}
        {aksi.setujui ? (
          <Button
            variant="primary"
            loading={sibuk}
            disabled={alasanSetujui !== null}
            aria-describedby={alasanSetujui === null ? undefined : `${id}-alasan-setujui`}
            onClick={() => void jalankan(() => api.setujui(d.request_id, j3 ? cocok : undefined), "Disetujui.")}
          >
            Setujui
          </Button>
        ) : null}
      </div>
      {aksi.setujui && alasanSetujui !== null ? (
        <p id={`${id}-alasan-setujui`} className="rs-field__hint">
          {alasanSetujui}
        </p>
      ) : null}
      {konfirmasi === "tutup" ? (
        <KonfirmasiAksi
          judul="Tutup permintaan ini sebagai penyalahgunaan?"
          labelAksi="Ya, tutup"
          sibuk={sibuk}
          onBatal={() => { tutupKonfirmasi("tutup"); }}
          onKirim={() => void jalankan(() => api.tutupPenyalahgunaan(d.request_id), "Ditutup sebagai penyalahgunaan.")}
        />
      ) : null}
      {konfirmasi === "tolak" ? (
        <KonfirmasiAksi
          judul="Tolak permintaan ini?"
          labelAksi="Ya, tolak"
          sibuk={sibuk}
          onBatal={() => { tutupKonfirmasi("tolak"); }}
          onKirim={() => {
            if (alasanTolak === "") {
              setGalatTolak("Pilih alasan untuk menolak.");
              return;
            }
            void jalankan(() => api.tolak(d.request_id, alasanTolak), "Ditolak.");
          }}
        >
          <div className="rs-field">
            <label className="rs-field__label" htmlFor={`${id}-alasan-tolak`}>
              Alasan penolakan
            </label>
            <select
              id={`${id}-alasan-tolak`}
              className="rs-field__input"
              value={alasanTolak}
              aria-invalid={galatTolak === null ? undefined : true}
              aria-describedby={galatTolak === null ? undefined : `${id}-galat-tolak`}
              onChange={(e) => {
                setAlasanTolak(e.target.value as AlasanTolak | "");
                setGalatTolak(null);
              }}
            >
              <option value="">Pilih alasan</option>
              {ALASAN_TOLAK.map((a) => (
                <option key={a.kode} value={a.kode}>
                  {a.label}
                </option>
              ))}
            </select>
            {galatTolak === null ? null : (
              <p id={`${id}-galat-tolak`} className="rs-field__error">
                <span aria-hidden="true" className="rs-field__error-icon">
                  !
                </span>
                <span>{galatTolak}</span>
              </p>
            )}
          </div>
        </KonfirmasiAksi>
      ) : null}
    </div>
  );
}
