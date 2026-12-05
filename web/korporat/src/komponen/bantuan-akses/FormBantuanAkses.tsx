"use client";

import { Alert, Button, TextField } from "@rs/ui";
import { useEffect, useId, useMemo, useRef, useState, type SyntheticEvent } from "react";
import { buatKlienBantuan, type KlienBantuan } from "../../lib/bantuan-akses/klien.ts";
import {
  ALASAN,
  BATAS_BANTUAN,
  ISIAN_BANTUAN_KOSONG,
  LABEL_BANTUAN,
  URUTAN_ISIAN,
  periksaBantuan,
  type GalatBantuan,
  type IsianBantuan,
  type NamaIsianBantuan,
} from "../../lib/bantuan-akses/model.ts";

export interface FormBantuanAksesProps {
  /** Hanya untuk test. */
  readonly klien?: KlienBantuan;
}

interface Selesai {
  readonly pesan: string | null;
}

/**
 * Formulir publik pemulihan akses HR (A32-T15 bagian P3; ADR-032 butir 7.3 Pengajuan; rancangan §3.1, wireframe
 * K02-1 usulan). Selalu merender formulir (KEPUTUSAN-1003): 404 apa pun = "belum tersedia" dan isian tetap ada.
 * Sesudah 202, pesan seragam server (`data.message`) dirender sebagai teks biasa, formulir disembunyikan, dan email
 * tidak dipantulkan (anti-enumerasi). Tanpa sesi dan tanpa cookie; isian hanya di memori.
 */
export function FormBantuanAkses({ klien }: FormBantuanAksesProps) {
  const api = useMemo(() => klien ?? buatKlienBantuan(), [klien]);
  const [isian, setIsian] = useState<IsianBantuan>(ISIAN_BANTUAN_KOSONG);
  const [galat, setGalat] = useState<GalatBantuan>({});
  const [ringkasanGalat, setRingkasanGalat] = useState<string | null>(null);
  const [galatKirim, setGalatKirim] = useState<string | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const [selesai, setSelesai] = useState<Selesai | null>(null);
  // Formulir terkunci sampai terhidrasi (pola review T1 F1-T103 B2): submit bawaan peramban sebelum JS jalan tidak
  // boleh mengirim email dan nama ke mana pun, termasuk ke URL lewat GET.
  const [siap, setSiap] = useState(false);
  const formulir = useRef<HTMLFormElement>(null);
  const pindahFokus = useRef<NamaIsianBantuan | null>(null);
  const idAlasan = useId();

  useEffect(() => {
    setSiap(true);
  }, []);

  // Fokus ke isian galat pertama setelah render (DG §5.3).
  useEffect(() => {
    const target = pindahFokus.current;
    pindahFokus.current = null;
    if (target === null) return;
    formulir.current?.querySelector<HTMLElement>(`[name="${target}"]`)?.focus();
  });

  if (selesai !== null) {
    return (
      <section aria-labelledby="judul-diterima" className="kp-daftar">
        <h1 id="judul-diterima" tabIndex={-1} ref={(el) => el?.focus()}>
          Permintaan diterima
        </h1>
        {/* Pesan seragam dari server, teks biasa (bukan markup); diumumkan sebagai pesan status (SC 4.1.3). */}
        <div role="status">{selesai.pesan === null ? null : <p>{selesai.pesan}</p>}</div>
        <div className="kp-baris-aksi kp-kiri">
          <a className="rs-btn rs-btn--primary" href="/auth/login">
            Kembali ke halaman masuk
          </a>
        </div>
      </section>
    );
  }

  const ubah = (nama: "email" | "requester_name" | "note") => (e: SyntheticEvent<HTMLInputElement | HTMLTextAreaElement>) => {
    const nilai = e.currentTarget.value;
    setIsian((s) => ({ ...s, [nama]: nilai }));
  };

  const tampilkanGalat = (g: GalatBantuan) => {
    const jumlah = Object.keys(g).length;
    setGalat(g);
    setRingkasanGalat(jumlah === 0 ? null : `Ada ${jumlah.toString()} isian yang perlu diperbaiki.`);
    pindahFokus.current = URUTAN_ISIAN.find((n) => g[n] !== undefined) ?? null;
  };

  const kirim = async (e: SyntheticEvent) => {
    e.preventDefault();
    if (sibuk) return;
    setGalatKirim(null);
    const g = periksaBantuan(isian);
    tampilkanGalat(g);
    if (Object.keys(g).length > 0) return;
    setSibuk(true);
    const h = await api.ajukan(isian);
    setSibuk(false);
    if (h.ok) {
      setSelesai({ pesan: h.data.message });
      return;
    }
    if (h.status === 422 && Object.keys(h.isian).length > 0) {
      const gs: GalatBantuan = {};
      for (const [field, pesan] of Object.entries(h.isian)) {
        if ((URUTAN_ISIAN as readonly string[]).includes(field)) gs[field as NamaIsianBantuan] = pesan;
      }
      tampilkanGalat(gs);
      if (Object.keys(gs).length === 0) setGalatKirim(h.pesan);
      return;
    }
    setGalatKirim(h.pesan);
  };

  const galatAlasan = galat.reason_code;
  const galatCatatan = galat.note;

  return (
    <section aria-labelledby="judul-bantuan" className="kp-daftar">
      <h1 id="judul-bantuan">Ajukan pemulihan akses akun HR</h1>
      <p>Untuk HR yang tidak dapat masuk karena nomor WhatsApp hilang atau berganti dan tidak memiliki kode pemulihan.</p>
      <Alert variant="info" title="Petugas Ruang Sehat tidak akan pernah meminta kode masuk, password, atau kode pemulihan Anda." />
      <noscript>
        <p>Formulir ini membutuhkan JavaScript. Aktifkan JavaScript di peramban Anda, lalu muat ulang halaman ini.</p>
      </noscript>
      {/* Lapis kedua bila terkirim tanpa JS: POST ke halaman ini (isian di badan, bukan di URL); fieldset terkunci. */}
      <form ref={formulir} method="post" action="/bantuan-akses" noValidate onSubmit={(e) => void kirim(e)} className="kp-bagian">
        <fieldset disabled={!siap} className="kp-fieldset">
          {ringkasanGalat === null ? null : (
            <p role="alert" className="rs-field__error">
              <span aria-hidden="true" className="rs-field__error-icon">
                !
              </span>
              <span>{ringkasanGalat}</span>
            </p>
          )}
          <TextField
            name="email"
            label={LABEL_BANTUAN.email}
            type="email"
            autoComplete="email"
            maxLength={BATAS_BANTUAN.email}
            value={isian.email}
            onChange={ubah("email")}
            required
            {...(galat.email === undefined ? {} : { error: galat.email })}
          />
          <TextField
            name="requester_name"
            label={LABEL_BANTUAN.requester_name}
            autoComplete="name"
            maxLength={BATAS_BANTUAN.requester_name}
            value={isian.requester_name}
            onChange={ubah("requester_name")}
            required
            {...(galat.requester_name === undefined ? {} : { error: galat.requester_name })}
          />
          <fieldset
            className="kp-fieldset kp-pilihan"
            aria-describedby={galatAlasan === undefined ? undefined : `${idAlasan}-galat`}
          >
            <legend className="rs-field__label">{LABEL_BANTUAN.reason_code}</legend>
            {ALASAN.map((a) => (
              <label key={a.kode} className="kp-pilihan__baris">
                <input
                  type="radio"
                  name="reason_code"
                  value={a.kode}
                  checked={isian.reason_code === a.kode}
                  aria-invalid={galatAlasan === undefined ? undefined : true}
                  onChange={() => {
                    setIsian((s) => ({ ...s, reason_code: a.kode }));
                  }}
                />
                <span>{a.label}</span>
              </label>
            ))}
            {galatAlasan === undefined ? null : (
              <p id={`${idAlasan}-galat`} className="rs-field__error">
                <span aria-hidden="true" className="rs-field__error-icon">
                  !
                </span>
                <span>{galatAlasan}</span>
              </p>
            )}
          </fieldset>
          <div className="rs-field">
            <label className="rs-field__label" htmlFor={`${idAlasan}-catatan`}>
              {LABEL_BANTUAN.note}
            </label>
            <textarea
              id={`${idAlasan}-catatan`}
              name="note"
              className="rs-field__input kp-textarea"
              rows={4}
              value={isian.note}
              onChange={ubah("note")}
              aria-invalid={galatCatatan === undefined ? undefined : true}
              aria-describedby={`${idAlasan}-catatan-petunjuk${galatCatatan === undefined ? "" : ` ${idAlasan}-catatan-galat`}`}
            />
            <p id={`${idAlasan}-catatan-petunjuk`} className="rs-field__hint">
              Maks. 500 karakter. Jangan tulis kode, password, atau kode pemulihan.
            </p>
            {galatCatatan === undefined ? null : (
              <p id={`${idAlasan}-catatan-galat`} className="rs-field__error">
                <span aria-hidden="true" className="rs-field__error-icon">
                  !
                </span>
                <span>{galatCatatan}</span>
              </p>
            )}
          </div>
          <p className="kp-kecil">
            Nomor WhatsApp baru tidak diminta di sini. Anda mendaftarkannya sendiri lewat tautan di email setelah
            permintaan disetujui.
          </p>
          {galatKirim === null ? null : (
            <Alert variant="danger" title="Permintaan belum terkirim">
              {galatKirim}
            </Alert>
          )}
          <div className="kp-baris-aksi kp-kiri">
            <Button type="submit" loading={sibuk} loadingLabel="Mengirim...">
              {galatKirim === null ? "Kirim permintaan" : "Coba lagi"}
            </Button>
          </div>
        </fieldset>
      </form>
      <p className="kp-kecil">
        Punya kode pemulihan? <a href="/auth/login">Masuk dengan kode pemulihan di halaman masuk.</a>
      </p>
    </section>
  );
}
