<#import "template.ftl" as layout>
<#import "rs-icons.ftl" as icon>
<#-- Halaman verifikasi WhatsApp mode reverse (autentikator rs-wa-otp-form dengan factor-mode=reverse, ADR-037, CR-062).
     Kode TIDAK ditampilkan sebagai teks ([USER] 2026-12-19 10:18): satu-satunya tempat kode adalah href tautan wa.me
     (rsWaRvTautan, disusun provider), yang membuka WhatsApp dengan pesan terisi. Provider tidak pernah memberi kode
     ke templat sebagai atribut tersendiri.
     Petunjuk nomor hanya empat digit terakhir (rsWaHint). Pemeriksaan status: tombol "Saya sudah mengirim" (name=login)
     dan js/rsWaKirim.js yang mengirim formulir yang sama tiap 5 detik selama halaman terlihat (tanpa endpoint baru).
     Panel simulator hanya dirender bila provider menyatakan rsWaRvSimulator (relay mode simulator DAN deploy-env
     local/staging; penjaga lapis 2 ADR-037 butir 7). -->
<@layout.registrationLayout displayMessage=false rsSplit=true; section>
<!-- template: login-rs-wa-kirim.ftl (ruang-sehat-korporat) -->
    <#if section = "header">
        ${msg("rsWaRvJudul")}
    <#elseif section = "rsIntro">
        <p class="rs-panel-form__bantuan"><#if rsWaHint??>${msg("rsWaRvBantuan", rsWaHint)}<#else>${msg("rsWaRvBantuanTanpaNomor")}</#if></p>
    <#elseif section = "form">
        <form id="kc-rs-wa-kirim-form" class="rs-form" action="${url.loginAction}" method="post" novalidate="novalidate"<#if rsWaRvAktif!false> data-rs-wa-periksa="${rsWaRvSisaDetik}"</#if>>
            <#if rsWaRvAktif!false>
                <ol class="rs-langkah">
                    <li class="rs-langkah__butir"><span class="rs-langkah__nomor" aria-hidden="true">1</span><span>${msg("rsWaRvLangkah1")}</span></li>
                    <li class="rs-langkah__butir"><span class="rs-langkah__nomor" aria-hidden="true">2</span><span><#if rsWaHint??>${msg("rsWaRvLangkah2", rsWaHint)}<#else>${msg("rsWaRvLangkah2TanpaNomor")}</#if></span></li>
                    <li class="rs-langkah__butir"><span class="rs-langkah__nomor" aria-hidden="true">3</span><span>${msg("rsWaRvLangkah3")}</span></li>
                </ol>
            </#if>

            <div id="kc-rs-wa-feedback">
                <#if message?has_content>
                    <div id="kc-rs-wa-${(message.type == 'error')?then('error', 'notice')}" class="rs-umpan rs-umpan--${(message.type == 'error')?then('galat', message.type)}" role="${(message.type == 'error')?then('alert', 'status')}">
                        <p class="kc-feedback-text">${kcSanitize(message.summary)?no_esc}</p>
                    </div>
                </#if>
            </div>

            <div class="rs-aksi">
                <#if rsWaRvAktif!false>
                    <#if rsWaRvTautan??>
                        <a id="kc-rs-wa-kirim" class="rs-tombol rs-tombol--utama" href="${rsWaRvTautan}" target="_blank" rel="noopener noreferrer" referrerpolicy="no-referrer">
                            <span>${msg("rsWaRvTombolKirim")}</span>
                            <@icon.material name="arrow_forward" size=18 />
                        </a>
                    <#else>
                        <p id="kc-rs-wa-tanpa-nomor" class="rs-umpan" role="note"><span class="kc-feedback-text">${msg("rsWaRvTanpaNomorBisnis")}</span></p>
                    </#if>
                    <button id="kc-login" name="login" value="1" type="submit" class="rs-tombol rs-tombol--sekunder">
                        <span>${msg("rsWaRvTombolSudah")}</span>
                    </button>
                </#if>
                <button id="kc-rs-wa-restart" name="restart" value="1" type="submit" formnovalidate class="rs-tombol rs-tombol--sekunder">
                    <span>${msg("rsWaRvTombolBaru")}</span>
                </button>
            </div>
            <#if rsWaRvAktif!false>
                <p id="kc-rs-wa-berlaku" class="rs-tautan-kecil">${msg("rsWaRvBerlaku")}</p>
            </#if>
        </form>
        <#if rsWaRvSimulator!false>
            <form id="kc-rs-wa-simulator" class="rs-form rs-simulator" action="${url.loginAction}" method="post" novalidate="novalidate">
                <fieldset class="rs-simulator__kotak">
                    <legend class="rs-simulator__judul">${msg("rsWaRvSimJudul")}</legend>
                    <p class="rs-simulator__bantuan">${msg("rsWaRvSimBantuan")}</p>
                    <div class="rs-kolom">
                        <label for="sim_sender" class="rs-label">${msg("rsWaRvSimNomor")}</label>
                        <input id="sim_sender" name="sim_sender" type="tel" class="rs-input rs-simulator__isian" autocomplete="off" inputmode="tel" maxlength="32" placeholder="08xx atau +628xx">
                    </div>
                    <div class="rs-kolom">
                        <label for="sim_text" class="rs-label">${msg("rsWaRvSimTeks")}</label>
                        <textarea id="sim_text" name="sim_text" class="rs-input rs-simulator__teks" rows="2" maxlength="1024" spellcheck="false"></textarea>
                    </div>
                    <button id="kc-rs-wa-simulate" name="simulate" value="1" type="submit" class="rs-tombol rs-tombol--sekunder">
                        <span>${msg("rsWaRvSimTombol")}</span>
                    </button>
                </fieldset>
            </form>
        </#if>
    <#elseif section = "rsFooter">
        <div class="rs-kaki">
            <div class="rs-keamanan">
                <span class="rs-keamanan__ikon"><@icon.material name="shield_lock" size=18 /></span>
                <span>${msg("rsWaRvCatatanKeamanan")}</span>
            </div>
        </div>
    </#if>
</@layout.registrationLayout>
