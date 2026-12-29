"use client";

import "./gambar-paket.css";
import { Alert, Button, Dialog, FileInput } from "@rs/ui";
import { useEffect, useId, useRef, useState } from "react";
import { periksaGambar, type KlienKatalog } from "../../lib/katalog/klien.ts";
import type { JenisLayanan } from "../../lib/katalog/model.ts";
import { PesanGalat } from "../PesanGalat.tsx";
import type { GalatTampil } from "../../lib/sesi.ts";

/**
 * URL objek (`blob:`) untuk gambar paket setiap jenis layanan yang punya gambar, dibaca lewat BFF bertoken CSRF
 * (`GET /backoffice/v1/service-types/{id}/image`). Kunci = `image_id` (berubah setiap gambar diganti), sehingga gambar
 * yang sama tidak dibaca ulang dan gambar lama dilepas dari memori. Gagal membaca = tanpa gambar mini (daftar tetap
 * berfungsi).
 */
export function useGambarJenis(api: KlienKatalog, daftar: readonly JenisLayanan[] | null): ReadonlyMap<string, string> {
  const [peta, setPeta] = useState<ReadonlyMap<string, string>>(new Map());
  const simpanan = useRef(new Map<string, string>());
  useEffect(() => {
    const status = { batal: false };
    const perlu = new Map<string, string>();
    for (const j of daftar ?? []) {
      if (typeof j.image_id === "string" && j.image_id !== "") perlu.set(j.image_id, j.service_type_id);
    }
    // Lepas URL objek gambar yang tidak dipakai lagi (diganti, dilepas, atau jenis dihapus).
    for (const [imageId, url] of simpanan.current) {
      if (!perlu.has(imageId)) {
        URL.revokeObjectURL(url);
        simpanan.current.delete(imageId);
      }
    }
    void (async () => {
      for (const [imageId, jenisId] of perlu) {
        if (simpanan.current.has(imageId)) continue;
        const h = await api.bacaGambar(jenisId);
        if (status.batal) return;
        if (!h.ok) continue;
        simpanan.current.set(imageId, URL.createObjectURL(h.data));
        setPeta(new Map(simpanan.current));
      }
    })();
    return () => {
      status.batal = true;
    };
  }, [api, daftar]);
  useEffect(() => {
    const s = simpanan.current;
    return () => {
      for (const url of s.values()) URL.revokeObjectURL(url);
      s.clear();
    };
  }, []);
  return peta;
}

/** Gambar mini di tabel master; dekoratif (nama jenis layanan ada di sel sebelahnya). */
export function GambarMini({ url }: { readonly url: string | undefined }) {
  if (url === undefined) return <span className="bo-gambar-kosong">Belum ada</span>;
  return (
    <span className="bo-gambar-mini">
      <img src={url} alt="" />
    </span>
  );
}

export interface DialogGambarPaketProps {
  readonly jenis: JenisLayanan;
  /** URL objek gambar yang sedang dipakai (dari {@link useGambarJenis}); kosong = belum ada atau belum termuat. */
  readonly urlSekarang: string | undefined;
  readonly api: KlienKatalog;
  readonly onTutup: () => void;
  /** Dipanggil setelah gambar tersimpan atau dilepas, dengan pesan untuk ringkasan halaman. */
  readonly onSelesai: (pesan: string) => void;
}

/**
 * Dialog gambar paket satu jenis layanan (KEPUTUSAN-1471): Super Admin memilih JPG/PNG paling besar 5 MB, melihat
 * pratinjau dengan potongan yang sama seperti kartu katalog HR, lalu menyimpan; atau melepas gambar sehingga kartu
 * kembali memakai ilustrasi bawaan. Pemeriksaan jenis dan ukuran di sini hanya untuk umpan balik cepat; server tetap
 * memeriksa isi berkas dan membuang metadata.
 */
export function DialogGambarPaket({ jenis, urlSekarang, api, onTutup, onSelesai }: DialogGambarPaketProps) {
  const uid = useId();
  const [berkas, setBerkas] = useState<File | null>(null);
  const [urlBaru, setUrlBaru] = useState<string | null>(null);
  const [galatBerkas, setGalatBerkas] = useState<string | null>(null);
  const [galat, setGalat] = useState<GalatTampil | null>(null);
  const [sibuk, setSibuk] = useState<"simpan" | "lepas" | null>(null);
  const adaGambar = typeof jenis.image_id === "string" && jenis.image_id !== "";

  useEffect(() => {
    if (berkas === null) {
      setUrlBaru(null);
      return;
    }
    const url = URL.createObjectURL(berkas);
    setUrlBaru(url);
    return () => {
      URL.revokeObjectURL(url);
    };
  }, [berkas]);

  const pilih = (f: File | null) => {
    setGalat(null);
    if (f === null) {
      setBerkas(null);
      setGalatBerkas(null);
      return;
    }
    const salah = periksaGambar(f);
    setGalatBerkas(salah);
    setBerkas(salah === null ? f : null);
  };

  const simpan = async () => {
    if (sibuk !== null) return;
    if (berkas === null) {
      setGalatBerkas("Pilih gambar JPG atau PNG lebih dulu.");
      return;
    }
    setSibuk("simpan");
    setGalat(null);
    const h = await api.unggahGambar(jenis.service_type_id, berkas);
    setSibuk(null);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    onSelesai(`Gambar paket ${jenis.name} disimpan. Kartu katalog HR untuk layanan ini memakai gambar baru.`);
  };

  const lepas = async () => {
    if (sibuk !== null) return;
    setSibuk("lepas");
    setGalat(null);
    const h = await api.lepasGambar(jenis.service_type_id);
    setSibuk(null);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    onSelesai(`Gambar paket ${jenis.name} dilepas. Kartu katalog HR kembali memakai ilustrasi bawaan.`);
  };

  const tampil = urlBaru ?? urlSekarang ?? null;
  const label = urlBaru !== null ? "Gambar baru (belum disimpan)" : adaGambar ? "Gambar sekarang" : null;
  const tutup = () => {
    if (sibuk === null) onTutup();
  };

  return (
    <Dialog
      open
      title={`Gambar paket ${jenis.name}`}
      description="Gambar tampil di kartu paket katalog HR perusahaan untuk semua rekanan yang menyediakan layanan ini. Perubahan dicatat di audit log."
      dismissible={sibuk === null}
      onClose={tutup}
      actions={
        <>
          <Button variant="secondary" type="button" disabled={sibuk !== null} onClick={tutup}>
            Batal
          </Button>
          {adaGambar && berkas === null ? (
            <Button
              variant="secondary"
              type="button"
              loading={sibuk === "lepas"}
              loadingLabel="Melepas..."
              disabled={sibuk === "simpan"}
              onClick={() => void lepas()}
            >
              Lepas gambar
            </Button>
          ) : null}
          <Button
            variant="primary"
            type="button"
            loading={sibuk === "simpan"}
            loadingLabel="Menyimpan..."
            disabled={sibuk === "lepas"}
            onClick={() => void simpan()}
          >
            Simpan gambar
          </Button>
        </>
      }
    >
      <div className="bo-gambar-pratinjau" data-gambar={tampil === null ? "kosong" : "ada"}>
        {tampil === null ? (
          <p className="bo-gambar-pratinjau__kosong">
            {adaGambar ? "Memuat gambar..." : "Belum ada gambar. Kartu katalog memakai ilustrasi bawaan."}
          </p>
        ) : (
          <>
            <img src={tampil} alt={`Pratinjau gambar paket ${jenis.name}`} />
            {label === null ? null : <span className="bo-gambar-pratinjau__label">{label}</span>}
          </>
        )}
      </div>
      <div className="rs-field">
        <label className="rs-field__label" htmlFor={`${uid}-berkas`}>
          {adaGambar ? "Ganti gambar" : "Pilih gambar"}
        </label>
        <FileInput
          id={`${uid}-berkas`}
          file={berkas}
          accept="image/jpeg,image/png,.jpg,.jpeg,.png"
          disabled={sibuk !== null}
          invalid={galatBerkas !== null}
          aria-describedby={`${uid}-hint${galatBerkas === null ? "" : ` ${uid}-galat`}`}
          onFileChange={pilih}
        />
        <p className="rs-field__hint" id={`${uid}-hint`}>
          JPG atau PNG paling besar 5 MB. Pakai foto atau ilustrasi mendatar tanpa data pribadi dan tanpa teks penting di
          tepi; pratinjau di atas menunjukkan potongan seperti di kartu katalog.
        </p>
        {galatBerkas === null ? null : (
          <p className="rs-field__error" id={`${uid}-galat`}>
            <span aria-hidden="true" className="rs-field__error-icon">
              !
            </span>
            <span>{galatBerkas}</span>
          </p>
        )}
      </div>
      {galat === null ? null : (
        <Alert variant="danger" title="Gambar belum tersimpan">
          <PesanGalat galat={galat} />
        </Alert>
      )}
    </Dialog>
  );
}
