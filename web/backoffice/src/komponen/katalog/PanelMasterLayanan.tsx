"use client";

import { Alert, Badge, Button, Dialog, RadioCard, RadioCardGroup, Skeleton, TextField } from "@rs/ui";
import { useCallback, useEffect, useMemo, useState, type SyntheticEvent } from "react";
import { KODE_CSRF_DITOLAK, PESAN_MASTER_HANYA_SUPER_ADMIN, buatKlienKatalog, type Gagal, type KlienKatalog } from "../../lib/katalog/klien.ts";
import {
  DESKRIPSI_MAKS,
  KODE_MAKS,
  LABEL_BUKAN_PAKET,
  LABEL_JENIS_PAKET,
  LABEL_PERLAKUAN_PPN,
  NAMA_MAKS,
  URUTAN_JENIS_PAKET,
  kodeTampakValid,
  labelJenisPaket,
  labelPerlakuanPpn,
  type JenisLayanan,
  type JenisPaket,
  type PerlakuanPpn,
} from "../../lib/katalog/model.ts";
import { DialogAlasan } from "../cms/DialogAlasan.tsx";
import { DialogGambarPaket, GambarMini, useGambarJenis } from "./GambarPaket.tsx";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";
import type { GalatTampil } from "../../lib/sesi.ts";

export interface PanelMasterLayananProps {
  readonly csrfToken: string;
  /**
   * Sub-peran dari profil sesi (`GET /backoffice/v1/me`): Super Admin melihat formulir dan aksi tulis master,
   * Keuangan melihat tombol "Atur PPN" (TD-341). Hanya tampilan; otorisasi tetap di API (ADR-012). Tanpa profil
   * (gagal dimuat) = hanya baca.
   */
  readonly superAdmin: boolean;
  readonly keuangan: boolean;
  /** Hanya untuk test. */
  readonly klien?: KlienKatalog;
}

interface Isian {
  kode: string;
  nama: string;
  deskripsi: string;
  jenis: JenisPaket | "";
}

const KOSONG: Isian = { kode: "", nama: "", deskripsi: "", jenis: "" };

const PILIHAN_PPN: readonly { readonly nilai: PerlakuanPpn; readonly ket: string }[] = [
  { nilai: "taxable", ket: "PPN dihitung dari harga rekanan dan margin, lalu ditambahkan ke total." },
  { nilai: "exempt", ket: "Tanpa PPN. Berbeda dari tarif 0%." },
];

/**
 * Master jenis layanan Ruang Sehat (CR-023, CR-047 C8): daftar, tambah, ubah, dan hapus dengan alasan. Jenis
 * layanan bertanda paket korporat tampil di katalog HR. Hanya Super Admin yang menulis master (KEPUTUSAN-577); admin
 * lain dapat melihat daftar, dan penolakan server (403) ditampilkan sebagai pesan jelas. Otorisasi tetap di API.
 */
export function PanelMasterLayanan({ csrfToken, superAdmin, keuangan, klien }: PanelMasterLayananProps) {
  const api = useMemo(() => klien ?? buatKlienKatalog(csrfToken), [klien, csrfToken]);
  const [daftar, setDaftar] = useState<readonly JenisLayanan[] | null>(null);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [galatAksi, setGalatAksi] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [isian, setIsian] = useState<Isian>(KOSONG);
  const [ubahId, setUbahId] = useState<string | null>(null);
  const [galatIsian, setGalatIsian] = useState<Partial<Record<keyof Isian, string>>>({});
  const [sibuk, setSibuk] = useState(false);
  const [hapus, setHapus] = useState<JenisLayanan | null>(null);
  const [ppn, setPpn] = useState<JenisLayanan | null>(null);
  const [pilihanPpn, setPilihanPpn] = useState<PerlakuanPpn | null>(null);
  const [galatPpn, setGalatPpn] = useState<GalatTampil | null>(null);
  const [belumPilih, setBelumPilih] = useState(false);
  const [gambar, setGambar] = useState<JenisLayanan | null>(null);

  const muat = useCallback(async () => {
    const h = await api.daftarJenis();
    if (h.ok) {
      setDaftar(h.data);
      setGalatMuat(null);
    } else {
      setGalatMuat(h);
    }
  }, [api]);

  useEffect(() => {
    void muat();
  }, [muat]);

  const petaGambar = useGambarJenis(api, daftar);
  const urlGambar = (j: JenisLayanan): string | undefined =>
    typeof j.image_id === "string" ? petaGambar.get(j.image_id) : undefined;

  const mulaiUbah = (j: JenisLayanan) => {
    setUbahId(j.service_type_id);
    setIsian({ kode: j.code, nama: j.name, deskripsi: j.description ?? "", jenis: j.package_kind ?? "" });
    setGalatIsian({});
    setGalatAksi(null);
    setInfo(null);
  };
  const batalUbah = () => {
    setUbahId(null);
    setIsian(KOSONG);
    setGalatIsian({});
  };

  const kirim = async (e: SyntheticEvent) => {
    e.preventDefault();
    if (sibuk) return;
    const g: Partial<Record<keyof Isian, string>> = {};
    if (ubahId === null && !kodeTampakValid(isian.kode.trim())) {
      g.kode = "Kode: huruf kecil, angka, dan garis bawah, diawali huruf (paling banyak 4 angka), misalnya mcu_dasar.";
    }
    if (isian.nama.trim() === "") g.nama = "Nama wajib diisi.";
    setGalatIsian(g);
    if (Object.keys(g).length > 0) return;
    setSibuk(true);
    setGalatAksi(null);
    setInfo(null);
    const nilai = {
      name: isian.nama,
      description: isian.deskripsi,
      package_kind: isian.jenis === "" ? null : isian.jenis,
    };
    const h = ubahId === null ? await api.buatJenis(isian.kode, nilai) : await api.ubahJenis(ubahId, nilai);
    setSibuk(false);
    if (!h.ok) {
      setGalatAksi(h);
      return;
    }
    setInfo(ubahId === null ? "Jenis layanan ditambahkan." : "Jenis layanan diperbarui.");
    batalUbah();
    await muat();
  };

  const hapusSekarang = async (alasan: string) => {
    if (hapus === null) return;
    setSibuk(true);
    const h = await api.hapusJenis(hapus.service_type_id, alasan);
    setSibuk(false);
    setHapus(null);
    if (!h.ok) {
      setGalatAksi(h);
      return;
    }
    setInfo("Jenis layanan dihapus. Layanan rekanan atas jenis ini tidak lagi tampil di katalog.");
    await muat();
  };

  const bukaPpn = (j: JenisLayanan) => {
    setGalatAksi(null);
    setInfo(null);
    setGalatPpn(null);
    setBelumPilih(false);
    setPilihanPpn(j.tax_treatment ?? null);
    setPpn(j);
  };
  const tutupPpn = () => {
    if (sibuk) return;
    setPpn(null);
  };
  const simpanPpn = async () => {
    if (ppn === null || sibuk) return;
    if (pilihanPpn === null) {
      setBelumPilih(true);
      return;
    }
    setSibuk(true);
    setGalatPpn(null);
    const h = await api.aturPpn(ppn.service_type_id, pilihanPpn);
    setSibuk(false);
    if (!h.ok) {
      setGalatPpn(h);
      return;
    }
    setPpn(null);
    setInfo(`Tanda PPN ${ppn.name} disimpan: ${LABEL_PERLAKUAN_PPN[pilihanPpn]}.`);
    await muat();
  };

  const belumDiizinkan = galatAksi?.status === 403 && galatAksi.kode !== KODE_CSRF_DITOLAK;

  return (
    <Halaman
      judul="Master jenis layanan"
      bantu={
        <>
          Daftar jenis layanan milik Ruang Sehat. Rekanan memilih dari daftar ini; jenis yang ditandai paket korporat
          tampil di katalog HR perusahaan, dengan gambar paket yang diunggah Super Admin bila ada. Tanda PPN (kena atau
          bebas) diatur Keuangan; jenis layanan yang belum ditandai tidak tampil di katalog HR dan belum dapat dipesan.
        </>
      }
    >

      {info === null ? null : <Alert variant="success" title="Berhasil">{info}</Alert>}
      {galatMuat === null ? null : <Alert variant="danger" title="Daftar tidak dapat dimuat"><PesanGalat galat={galatMuat} /></Alert>}
      {galatAksi === null ? null : (
        <Alert variant={belumDiizinkan ? "warning" : "danger"} title={belumDiizinkan ? "Belum diizinkan" : "Tidak dapat disimpan"}>
          {belumDiizinkan ? PESAN_MASTER_HANYA_SUPER_ADMIN : <PesanGalat galat={galatAksi} />}
        </Alert>
      )}

      {!superAdmin ? null : (
      <form className="bo-form" aria-labelledby="judul-form-jenis" noValidate onSubmit={(e) => void kirim(e)}>
        <h2 id="judul-form-jenis">{ubahId === null ? "Tambah jenis layanan" : "Ubah jenis layanan"}</h2>
        <TextField
          label="Kode"
          name="kode"
          autoComplete="off"
          maxLength={KODE_MAKS}
          required
          disabled={ubahId !== null}
          value={isian.kode}
          hint="Dipakai sistem dan tidak dapat diubah. Huruf kecil, angka, dan garis bawah."
          {...(galatIsian.kode === undefined ? {} : { error: galatIsian.kode })}
          onChange={(e) => {
            setIsian({ ...isian, kode: e.target.value });
          }}
        />
        <TextField
          label="Nama"
          name="nama"
          autoComplete="off"
          maxLength={NAMA_MAKS}
          required
          value={isian.nama}
          {...(galatIsian.nama === undefined ? {} : { error: galatIsian.nama })}
          onChange={(e) => {
            setIsian({ ...isian, nama: e.target.value });
          }}
        />
        <TextField
          label="Isi paket (deskripsi)"
          name="deskripsi"
          autoComplete="off"
          maxLength={DESKRIPSI_MAKS}
          value={isian.deskripsi}
          onChange={(e) => {
            setIsian({ ...isian, deskripsi: e.target.value });
          }}
        />
        <div className="rs-field">
          <label className="rs-field__label" htmlFor="jenis-paket">
            Jenis paket korporat
          </label>
          <select
            id="jenis-paket"
            className="rs-field__input"
            value={isian.jenis}
            onChange={(e) => {
              setIsian({ ...isian, jenis: e.target.value as JenisPaket | "" });
            }}
          >
            <option value="">{LABEL_BUKAN_PAKET}</option>
            {URUTAN_JENIS_PAKET.map((k) => (
              <option key={k} value={k}>
                {LABEL_JENIS_PAKET[k]}
              </option>
            ))}
          </select>
        </div>
        <div className="bo-aksi">
          {ubahId === null ? null : (
            <Button variant="secondary" onClick={batalUbah} disabled={sibuk}>
              Batal ubah
            </Button>
          )}
          <Button variant="primary" type="submit" loading={sibuk} loadingLabel="Menyimpan...">
            {ubahId === null ? "Tambah jenis layanan" : "Simpan perubahan"}
          </Button>
        </div>
      </form>
      )}

      {daftar === null && galatMuat === null ? <Skeleton lines={4} /> : null}
      {daftar === null ? null : daftar.length === 0 ? (
        <Alert variant="info" title="Belum ada jenis layanan">
          Daftar masih kosong. Jenis layanan pertama ditambahkan lewat formulir di atas.
        </Alert>
      ) : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel">
            <caption className="bo-sr">Jenis layanan di master</caption>
            <thead>
              <tr>
                <th scope="col" className="bo-dp-opsional">
                  Kode
                </th>
                <th scope="col" className="bo-dp-opsional">
                  Gambar
                </th>
                <th scope="col">Nama</th>
                <th scope="col" className="bo-dp-opsional">
                  Jenis paket korporat
                </th>
                <th scope="col">PPN</th>
                {superAdmin || keuangan ? <th scope="col">Aksi</th> : null}
              </tr>
            </thead>
            <tbody>
              {daftar.map((j) => (
                <tr key={j.service_type_id}>
                  <td className="bo-dp-opsional">{j.code}</td>
                  <td className="bo-dp-opsional">
                    <GambarMini url={urlGambar(j)} />
                  </td>
                  <td>
                    {j.name}
                    {/* Ponsel (TD-341): kolom Kode dan Jenis paket disembunyikan supaya PPN dan Aksi tetap terlihat. */}
                    <span className="bo-sub bo-dp-ponsel">
                      {j.code} · {labelJenisPaket(j.package_kind)}
                    </span>
                  </td>
                  <td className="bo-dp-opsional">
                    <Badge tone={j.package_kind === null || j.package_kind === undefined ? "neutral" : "info"}>
                      {labelJenisPaket(j.package_kind)}
                    </Badge>
                  </td>
                  <td>
                    <Badge tone={j.tax_treatment === null || j.tax_treatment === undefined ? "warning" : "neutral"}>
                      {labelPerlakuanPpn(j.tax_treatment)}
                    </Badge>
                  </td>
                  {!superAdmin && !keuangan ? null : (
                  <td>
                    <div className="bo-aksi">
                      {!keuangan ? null : (
                        <Button
                          variant="secondary"
                          aria-label={`Atur PPN ${j.name}`}
                          onClick={() => {
                            bukaPpn(j);
                          }}
                        >
                          Atur PPN
                        </Button>
                      )}
                      {!superAdmin ? null : (
                      <>
                      <Button
                        variant="secondary"
                        aria-label={`Ubah ${j.name}`}
                        onClick={() => {
                          mulaiUbah(j);
                        }}
                      >
                        Ubah
                      </Button>
                      <Button
                        variant="secondary"
                        aria-label={`Gambar paket ${j.name}`}
                        onClick={() => {
                          setGalatAksi(null);
                          setInfo(null);
                          setGambar(j);
                        }}
                      >
                        Gambar
                      </Button>
                      <Button
                        variant="secondary"
                        aria-label={`Hapus ${j.name}`}
                        onClick={() => {
                          setGalatAksi(null);
                          setInfo(null);
                          setHapus(j);
                        }}
                      >
                        Hapus
                      </Button>
                      </>
                      )}
                    </div>
                  </td>
                  )}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      {ppn === null ? null : (
        <Dialog
          open
          title={`Atur PPN ${ppn.name}`}
          description="Perubahan berlaku untuk ringkasan harga berikutnya. Pesanan korporat yang sudah dikonfirmasi tetap memakai PPN yang terkunci saat konfirmasi. Perubahan dicatat di audit log."
          dismissible={!sibuk}
          onClose={tutupPpn}
          actions={
            <>
              <Button variant="secondary" type="button" disabled={sibuk} onClick={tutupPpn}>
                Batal
              </Button>
              <Button variant="primary" type="button" loading={sibuk} loadingLabel="Menyimpan..." onClick={() => void simpanPpn()}>
                Simpan tanda PPN
              </Button>
            </>
          }
        >
          <p className="bo-bantu">
            Tanda sekarang: <strong>{labelPerlakuanPpn(ppn.tax_treatment)}</strong>
          </p>
          <RadioCardGroup legend="Tanda PPN" {...(belumPilih ? { error: "Pilih Kena PPN atau Bebas PPN." } : {})}>
            {PILIHAN_PPN.map((p) => (
              <RadioCard
                key={p.nilai}
                name="tanda-ppn"
                value={p.nilai}
                title={LABEL_PERLAKUAN_PPN[p.nilai]}
                description={p.ket}
                checked={pilihanPpn === p.nilai}
                disabled={sibuk}
                onChange={() => {
                  setPilihanPpn(p.nilai);
                  setBelumPilih(false);
                  setGalatPpn(null);
                }}
              />
            ))}
          </RadioCardGroup>
          {galatPpn === null ? null : (
            <Alert variant="danger" title="Tanda PPN belum disimpan">
              <PesanGalat galat={galatPpn} />
            </Alert>
          )}
        </Dialog>
      )}

      {gambar === null ? null : (
        <DialogGambarPaket
          jenis={gambar}
          urlSekarang={urlGambar(gambar)}
          api={api}
          onTutup={() => {
            setGambar(null);
          }}
          onSelesai={(pesan) => {
            setGambar(null);
            setInfo(pesan);
            void muat();
          }}
        />
      )}

      {hapus === null ? null : (
        <DialogAlasan
          judul={`Hapus ${hapus.name}?`}
          penjelasan="Jenis layanan ini hilang dari master, dan layanan rekanan atas jenis ini tidak lagi tampil di katalog. Data tetap tersimpan untuk jejak audit."
          labelAksi="Hapus jenis layanan"
          sibuk={sibuk}
          onBatal={() => {
            setHapus(null);
          }}
          onKirim={(alasan) => void hapusSekarang(alasan)}
        />
      )}
    </Halaman>
  );
}
