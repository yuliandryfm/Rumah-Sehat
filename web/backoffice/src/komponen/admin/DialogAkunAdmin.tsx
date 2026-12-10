"use client";

import { Alert, Button, Checkbox, Dialog, TextField } from "@rs/ui";
import { useId, useRef, useState } from "react";
import type { KlienAdmin } from "../../lib/admin/klien.ts";
import {
  SUB_PERAN_ADMIN,
  adaGalat,
  periksaAkunBaru,
  type AkunAdmin,
  type GalatAkunBaru,
  type KodeSubPeran,
} from "../../lib/admin/model.ts";

/** Batas alasan penonaktifan sama dengan API (`reason` maks 500). */
const BATAS_ALASAN = 500;

function GalatKelompok({ teks }: { teks: string | undefined }) {
  if (teks === undefined) return null;
  return (
    <p role="alert" className="rs-field__error">
      <span aria-hidden="true" className="rs-field__error-icon">
        !
      </span>
      <span>{teks}</span>
    </p>
  );
}

/**
 * Dialog tambah admin (US-208 AC1). Akun tercatat langsung dengan status "Undangan diproses"; pengguna Keycloak dan
 * email undangan (berlaku 24 jam, wajib menyiapkan kata sandi dan aplikasi autentikator saat pertama masuk) dikerjakan
 * worker IdP di latar belakang (TD-102). NIK staf hanya diminta bila Verifikator dipilih dan tidak ditampilkan ulang.
 */
export function DialogTambahAdmin({
  klien,
  onSelesai,
  onBatal,
}: {
  klien: KlienAdmin;
  onSelesai: (pesan: string) => void;
  onBatal: () => void;
}) {
  const [email, setEmail] = useState("");
  const [nama, setNama] = useState("");
  const [dipilih, setDipilih] = useState<readonly KodeSubPeran[]>([]);
  const [nik, setNik] = useState("");
  const [galat, setGalat] = useState<GalatAkunBaru>({});
  const [galatServer, setGalatServer] = useState<string | null>(null);
  const [kirim, setKirim] = useState(false);
  const butuhNik = dipilih.includes("verifier");

  const alih = (kode: KodeSubPeran, nyala: boolean) => {
    setDipilih((d) => (nyala ? [...d.filter((k) => k !== kode), kode] : d.filter((k) => k !== kode)));
    setGalat((g) => ({ ...g, subPeran: undefined }));
    setGalatServer(null);
  };

  const simpan = async () => {
    const g = periksaAkunBaru(email, nama, dipilih, nik);
    setGalat(g);
    if (adaGalat(g)) return;
    setKirim(true);
    setGalatServer(null);
    const r = await klien.buat({ email, namaLengkap: nama, subPeran: dipilih, ...(butuhNik ? { nikStaf: nik } : {}) });
    setKirim(false);
    setNik("");
    if (r.ok) {
      onSelesai(`Undangan untuk ${email.trim().toLowerCase()} sedang diproses. Email aktivasi terkirim dalam beberapa menit dan berlaku 24 jam.`);
    } else {
      setGalatServer(r.pesan);
    }
  };

  return (
    <Dialog
      open
      title="Tambah admin"
      description="Admin baru menerima email undangan untuk memverifikasi email, membuat kata sandi, dan memasang aplikasi autentikator."
      onClose={onBatal}
      dismissible={!kirim}
      actions={
        <>
          <Button variant="secondary" onClick={onBatal} disabled={kirim}>
            Batal
          </Button>
          <Button loading={kirim} loadingLabel="Mengirim..." onClick={() => void simpan()}>
            Kirim undangan
          </Button>
        </>
      }
    >
      <form
        className="bo-form"
        noValidate
        aria-label="Data admin baru"
        onSubmit={(e) => {
          e.preventDefault();
          void simpan();
        }}
      >
        <TextField
          label="Email kerja"
          type="email"
          autoComplete="off"
          value={email}
          maxLength={254}
          disabled={kirim}
          onChange={(e) => {
            setEmail(e.target.value);
            setGalat((g) => ({ ...g, email: undefined }));
            setGalatServer(null);
          }}
          {...(galat.email === undefined ? {} : { error: galat.email })}
        />
        <TextField
          label="Nama lengkap"
          autoComplete="off"
          value={nama}
          maxLength={200}
          disabled={kirim}
          onChange={(e) => {
            setNama(e.target.value);
            setGalat((g) => ({ ...g, nama: undefined }));
          }}
          {...(galat.nama === undefined ? {} : { error: galat.nama })}
        />
        <fieldset className="bo-fieldset">
          <legend>Sub-peran</legend>
          {SUB_PERAN_ADMIN.map((s) => (
            <Checkbox
              key={s.kode}
              label={s.label}
              checked={dipilih.includes(s.kode)}
              onChange={(e) => {
                alih(s.kode, e.target.checked);
              }}
              disabled={kirim}
            />
          ))}
          <GalatKelompok teks={galat.subPeran} />
        </fieldset>
        {butuhNik ? (
          <TextField
            label="NIK staf (16 digit)"
            hint="Wajib untuk Verifikator, dipakai agar Verifikator tidak memutuskan pengajuan identitasnya sendiri. Tidak ditampilkan lagi setelah disimpan."
            type="password"
            inputMode="numeric"
            autoComplete="off"
            value={nik}
            maxLength={16}
            disabled={kirim}
            onChange={(e) => {
              setNik(e.target.value);
              setGalat((g) => ({ ...g, nik: undefined }));
            }}
            {...(galat.nik === undefined ? {} : { error: galat.nik })}
          />
        ) : null}
        {galatServer === null ? null : (
          <Alert variant="danger" title="Admin belum ditambahkan">
            {galatServer}
          </Alert>
        )}
        {/* Enter di kolom isian mengirim form. */}
        <button type="submit" hidden aria-hidden="true" tabIndex={-1} />
      </form>
    </Dialog>
  );
}

/**
 * Konfirmasi penonaktifan akun admin lain (US-208 AC2, AC5): alasan wajib (tidak masuk audit log sebagai teks bebas),
 * akses backend tertutup seketika dan sesi Keycloak diakhiri worker IdP.
 */
export function DialogNonaktifkanAdmin({
  akun,
  klien,
  onSelesai,
  onBatal,
}: {
  akun: AkunAdmin;
  klien: KlienAdmin;
  onSelesai: (pesan: string) => void;
  onBatal: () => void;
}) {
  const id = useId();
  const [alasan, setAlasan] = useState("");
  const [galat, setGalat] = useState<string | null>(null);
  const [galatServer, setGalatServer] = useState<string | null>(null);
  const [kirim, setKirim] = useState(false);
  const fokus = useRef<HTMLTextAreaElement>(null);

  const nonaktifkan = async () => {
    if (alasan.trim() === "") {
      setGalat("Alasan wajib diisi, misalnya \"kontrak kerja berakhir\".");
      return;
    }
    setKirim(true);
    setGalatServer(null);
    const r = await klien.nonaktifkan(akun.account_id, alasan);
    setKirim(false);
    if (r.ok) {
      onSelesai(`Akun ${akun.full_name} dinonaktifkan. Akses ke back office langsung tertutup.`);
    } else {
      setGalatServer(r.pesan);
    }
  };

  return (
    <Dialog
      open
      role="alertdialog"
      title={`Nonaktifkan ${akun.full_name}?`}
      description="Akun tidak dapat masuk lagi dan semua sesinya diakhiri. Riwayat dan audit log akun tetap tersimpan."
      onClose={onBatal}
      dismissible={!kirim}
      initialFocusRef={fokus}
      actions={
        <>
          <Button variant="secondary" onClick={onBatal} disabled={kirim}>
            Batal
          </Button>
          <Button variant="destructive" loading={kirim} loadingLabel="Menonaktifkan..." onClick={() => void nonaktifkan()}>
            Nonaktifkan akun
          </Button>
        </>
      }
    >
      <div className="rs-field">
        <label htmlFor={`${id}-a`} className="rs-field__label">
          Alasan (wajib)
        </label>
        <textarea
          id={`${id}-a`}
          ref={fokus}
          className="rs-field__input bo-textarea"
          rows={3}
          maxLength={BATAS_ALASAN}
          value={alasan}
          disabled={kirim}
          aria-invalid={galat === null ? undefined : true}
          aria-describedby={galat === null ? undefined : `${id}-e`}
          onChange={(e) => {
            setAlasan(e.target.value);
            setGalat(null);
          }}
        />
        {galat === null ? null : (
          <p id={`${id}-e`} className="rs-field__error">
            <span aria-hidden="true" className="rs-field__error-icon">
              !
            </span>
            <span>{galat}</span>
          </p>
        )}
      </div>
      {galatServer === null ? null : (
        <Alert variant="danger" title="Akun belum dinonaktifkan">
          {galatServer}
        </Alert>
      )}
    </Dialog>
  );
}
