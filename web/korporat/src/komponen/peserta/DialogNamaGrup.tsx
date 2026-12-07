"use client";

import { Alert, Button, Dialog, TextField } from "@rs/ui";
import { useEffect, useRef, useState } from "react";
import {
  KODE_GRUP_NAMA_DUPLIKAT,
  KODE_GRUP_SUDAH_DIUBAH,
  PESAN_NAMA_DUPLIKAT,
  type Grup,
  type GagalGrup,
  type HasilGrup,
} from "../../lib/grup/klien.ts";
import { PANJANG_NAMA_GRUP_MAKS, periksaNamaGrup } from "../../lib/grup/model.ts";

export interface DialogNamaGrupProps {
  readonly buka: boolean;
  /** "Buat grup" atau "Ganti nama grup". */
  readonly judul: string;
  readonly tombol: string;
  readonly namaAwal: string;
  readonly simpan: (nama: string) => Promise<HasilGrup<Grup>>;
  readonly tutup: () => void;
  readonly berhasil: (grup: Grup) => void;
  /** Hanya ganti nama: dipanggil bila `3129` dan HR memilih "Muat ulang". */
  readonly muatUlang?: () => Promise<void>;
  /** Galat yang bukan milik isian (mis. 403 akses, 404 grup hilang) diteruskan ke halaman. */
  readonly galatLain?: (g: GagalGrup) => void;
}

const PETUNJUK = "Tuliskan nama yang menggambarkan kelompoknya, seperti lokasi atau divisi. Jangan memakai informasi kesehatan karyawan.";

/**
 * Dialog nama grup untuk buat dan ganti nama (CR-051 P3, US-1919 AC2-AC4). Nama kembar (`3128`) tampil di isian;
 * versi basi (`3129`) tampil sebagai peringatan dengan "Muat ulang" dan "Simpan" tidak dapat dipakai sampai dimuat ulang.
 * Pemeriksaan di layar hanya wajib-isi dan panjang; keunikan diputuskan server.
 */
export function DialogNamaGrup({ buka, judul, tombol, namaAwal, simpan, tutup, berhasil, muatUlang, galatLain }: DialogNamaGrupProps) {
  const [nama, setNama] = useState(namaAwal);
  const [galatNama, setGalatNama] = useState<string | null>(null);
  const [basi, setBasi] = useState<GagalGrup | null>(null);
  const [umum, setUmum] = useState<GagalGrup | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const isian = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!buka) return;
    setNama(namaAwal);
    setGalatNama(null);
    setBasi(null);
    setUmum(null);
    setSibuk(false);
  }, [buka, namaAwal]);

  const kirim = async () => {
    if (sibuk || basi !== null) return;
    const salah = periksaNamaGrup(nama);
    if (salah !== null) {
      setGalatNama(salah);
      isian.current?.focus();
      return;
    }
    setGalatNama(null);
    setUmum(null);
    setSibuk(true);
    const h = await simpan(nama.trim());
    setSibuk(false);
    if (h.ok) {
      berhasil(h.data);
      return;
    }
    if (h.kode === KODE_GRUP_NAMA_DUPLIKAT) {
      setGalatNama(h.isian["name"] ?? PESAN_NAMA_DUPLIKAT);
      isian.current?.focus();
    } else if (h.kode === KODE_GRUP_SUDAH_DIUBAH) {
      setBasi(h);
    } else if (h.status === 403 || h.status === 401 || h.status === 404) {
      galatLain?.(h);
    } else if (h.isian["name"] !== undefined) {
      setGalatNama(h.isian["name"]);
      isian.current?.focus();
    } else {
      setUmum(h);
    }
  };

  const ulang = async () => {
    if (muatUlang === undefined) return;
    setSibuk(true);
    await muatUlang();
    setSibuk(false);
  };

  return (
    <Dialog
      open={buka}
      title={judul}
      dismissible={!sibuk}
      onClose={tutup}
      initialFocusRef={isian}
      actions={
        <>
          <Button variant="secondary" onClick={tutup} disabled={sibuk}>
            Batal
          </Button>
          {basi !== null && muatUlang !== undefined ? (
            <Button variant="secondary" onClick={() => void ulang()} loading={sibuk} loadingLabel="Memuat...">
              Muat ulang
            </Button>
          ) : null}
          <Button onClick={() => void kirim()} loading={sibuk && basi === null} loadingLabel="Menyimpan..." disabled={basi !== null}>
            {tombol}
          </Button>
        </>
      }
    >
      {basi === null ? null : (
        <Alert variant="warning" icon="warning" title="Grup sudah diubah HR lain">
          {basi.pesan}
        </Alert>
      )}
      {umum === null ? null : (
        <Alert variant="danger" title="Belum disimpan">
          {umum.pesan}
        </Alert>
      )}
      <form
        noValidate
        className="kp-dialog-isi"
        onSubmit={(e) => {
          e.preventDefault();
          void kirim();
        }}
      >
        <div
          ref={(el) => {
            isian.current = el?.querySelector("input") ?? null;
          }}
        >
          <TextField
            label="Nama grup"
            name="name"
            autoComplete="off"
            required
            maxLength={PANJANG_NAMA_GRUP_MAKS + 50}
            placeholder="Contoh: Kantor Pusat Jakarta"
            hint={PETUNJUK}
            value={nama}
            onChange={(e) => {
              setNama(e.target.value);
              setGalatNama(null);
            }}
            {...(galatNama === null ? {} : { error: galatNama })}
          />
          <p className="kp-penghitung kp-kecil kp-tanpa-nilai">
            {Array.from(nama.trim()).length}/{PANJANG_NAMA_GRUP_MAKS}
          </p>
        </div>
      </form>
    </Dialog>
  );
}
