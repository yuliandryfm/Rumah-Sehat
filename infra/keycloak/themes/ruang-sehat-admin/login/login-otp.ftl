<#import "template.ftl" as layout>
<#import "rs-ikon.ftl" as ikon>
<#-- Halaman kode autentikator (TOTP), realm `admin`, langkah 2 (CR-055 paket 2): rancangan arah 4 hijau layar #masuk
     (docs/design/backoffice-2026-12/arah-4-hijau/01-masuk-*.png) diikuti apa adanya. Turunan login-otp.ftl
     keycloak.v2 26.8.2 / tema ruang-sehat (F1-T73) dengan kontrak formulir tetap: id kc-otp-login-form, isian `otp`,
     `selectedCredentialId`, tombol kc-login.
     - Kotak per digit (pola KEPUTUSAN-1582): SATU isian sungguhan `otp` (one-time-code, inputmode numeric karena
       kebijakan realm TOTP 6 digit angka, maxlength = rsKodePanjang) ditambah kotak dekoratif aria-hidden. Peningkatan
       progresif lewat berkas js/rsKodeAngka.js dari origin Keycloak; tanpa JavaScript isian biasa yang tampil.
       rsKodePanjang dijaga test statis web/scripts/keycloak-tema-admin.test.ts sama dengan otpPolicyDigits realm.
     - Pilihan perangkat (lebih dari satu kredensial OTP) memakai radio bernama selectedCredentialId, bukan onclick dan
       skrip sebaris bawaan.
     - Petunjuk Layanan Pelanggan (US-103 AC8, #kc-cs-hint) dipertahankan. -->
<@layout.registrationLayout displayMessage=!messagesPerField.existsError('totp') rsLangkah=2; section>
<!-- template: login-otp.ftl (ruang-sehat-admin) -->
    <#if section = "header">
        ${msg("rsOtpJudul")}
    <#elseif section = "rsIntro">
        <p class="rs-bo-bantuan">${msg("rsOtpBantuan")}</p>
    <#elseif section = "form">
        <#assign rsGagalKode = messagesPerField.existsError('totp')>
        <#assign panjang = properties.rsKodePanjang?trim?number>
        <form id="kc-otp-login-form" class="rs-bo-form" action="${url.loginAction}" method="post">
            <#if otpLogin.userOtpCredentials?size gt 1>
                <fieldset class="rs-bo-perangkat">
                    <legend class="rs-bo-label-isian">${msg("rsOtpPilihPerangkat")}</legend>
                    <#list otpLogin.userOtpCredentials as otpCredential>
                        <label class="rs-bo-perangkat__butir" for="kc-otp-credential-${otpCredential?index}">
                            <input id="kc-otp-credential-${otpCredential?index}" type="radio" name="selectedCredentialId" value="${otpCredential.id}"<#if otpCredential.id == (otpLogin.selectedCredentialId!'')> checked</#if>>
                            <span>${otpCredential.userLabel!msg("rsOtpPerangkatTanpaNama")}</span>
                        </label>
                    </#list>
                </fieldset>
            <#else>
                <input id="selectedCredentialId" type="hidden" name="selectedCredentialId" value="${otpLogin.selectedCredentialId!''}">
            </#if>

            <div class="rs-bo-field">
                <label for="otp" class="rs-bo-label-isian">${msg("rsOtpLabel")}</label>
                <div class="rs-kode<#if rsGagalKode> rs-kode--galat</#if>" data-rs-kode="${panjang?c}">
                    <input id="otp" name="otp" type="text" class="rs-bo-input rs-kode__isian" autocomplete="one-time-code" inputmode="numeric" pattern="[0-9]*" maxlength="${panjang?c}" autocorrect="off" spellcheck="false" required autofocus<#if rsGagalKode> aria-invalid="true" aria-describedby="input-error-otp-code"</#if>>
                    <div class="rs-kode__kotak" aria-hidden="true"><#list 1..panjang as i><span class="rs-kode__sel"></span></#list></div>
                </div>
                <#if rsGagalKode>
                    <div id="input-error-otp-code" class="rs-bo-umpan rs-bo-umpan--galat" role="alert">
                        <p class="kc-feedback-text">${kcSanitize(messagesPerField.get('totp'))?no_esc}</p>
                    </div>
                </#if>
            </div>

            <button id="kc-login" name="login" type="submit" class="rs-bo-tombol rs-bo-tombol--utama">
                <span>${msg("doLogIn")}</span>
                <@ikon.garis name="panah" />
            </button>
        </form>
    <#elseif section = "rsCatatan">
        <p class="rs-bo-catat"><@ikon.garis name="perisai" /><span>${msg("rsCatatanKode")}</span></p>
        <div id="kc-cs-hint" class="rs-bo-cs" role="note">
            <p>${msg("rsHubungiLayananPelanggan")}</p>
        </div>
    </#if>
</@layout.registrationLayout>
