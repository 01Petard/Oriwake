// [INPUT]: 专用窗口主文档、目标视频编号和一次媒体操作。
// [OUTPUT]: 只返回枚举状态、视频编号与媒体时钟。
// [POS]: 由 player.rs 注入固定代码，在操作前重复核对来源与目标。
// [PROTOCOL]: Update this header on change, then check AGENTS.md
const reply = (state, fields = {}) => JSON.stringify({state, ...fields})
if (location.href === 'about:blank') return reply('wait')
let id, video
if (bili) {
    if (['passport.bilibili.com', 'security.bilibili.com'].includes(location.hostname)) return reply('login')
    if (location.origin !== 'https://www.bilibili.com') return reply('blocked')
    if (document.title.includes('验证码') || [...document.querySelectorAll('.bili-mini-mask, .geetest_panel')].some(el => el.offsetHeight && getComputedStyle(el).visibility !== 'hidden')) return reply('login')
    const videoId = url => url.origin === location.origin && /^\/video\/(BV[a-zA-Z0-9]{10})\/?$/.exec(url.pathname)?.[1]
    if (!expected) {
        if (location.pathname !== '/') return reply('blocked')
        const ids = [...document.querySelectorAll('a[href*="/video/BV"]')]
            .filter(a => !a.closest('.bili-video-card.is-ad, .is-ad, .ad-report'))
            .map(a => videoId(new URL(a.href))).filter(Boolean)
        return ids.length ? reply('list', {ids:[...new Set(ids)].slice(0,12)}) : reply('wait')
    }
    if (location.pathname === '/') return reply('wait')
    id = videoId(new URL(location.href))
    if (id !== expected) return reply('blocked')
    const root = document.querySelector('#bilibili-player, #bilibiliPlayer, .bpx-player-container')
    if (!root) return reply('wait')
    if (root.querySelector('.bpx-player-error-container:not([style*="display: none"]) .bpx-player-error-message')?.offsetHeight) return reply('blocked')
    video = root.querySelector('video.bpx-player-video, .bpx-player-video-wrap video, bwp-video')
} else {
    if (['accounts.google.com','consent.youtube.com'].includes(location.hostname)) return reply('login')
    if (location.origin !== 'https://www.youtube.com') return reply('blocked')
    if (document.querySelector('ytd-consent-bump-v2-lightbox, #captcha-form')) return reply('login')
    if (!expected) {
        if (location.pathname !== '/results') return reply('wait')
        const ids = [...document.querySelectorAll('ytd-video-renderer a#video-title[href^="/watch?"]')]
            .filter(a => !a.closest('ytd-ad-slot-renderer') && !a.closest('ytd-video-renderer').querySelector('[overlay-style="LIVE"]'))
            .map(a => new URL(a.href).searchParams.get('v')).filter(Boolean)
        return ids.length ? reply('list', {ids:[...new Set(ids)].slice(0,12)}) : reply('wait')
    }
    if (location.pathname !== '/watch') return reply('wait')
    id = new URL(location.href).searchParams.get('v')
    if (id !== expected) return reply('blocked')
    const player = document.querySelector('#movie_player')
    if (!player) return reply('wait')
    if (player.classList.contains('ytp-live')) return reply('live')
    if (player.matches('.ad-showing,.ad-interrupting')) return reply('ad')
    if (player.querySelector('.ytp-error-content-wrap')) return reply('blocked')
    video = player.querySelector('video.html5-main-video')
}
if (!video || video.readyState < 1 || video.seeking) return reply('wait')
if (!Number.isFinite(video.duration)) return reply('live')
if (action === 'play') { video.play().catch(() => {}); return reply('sent') }
if (typeof action === 'number') {
    if (action < 0 || action >= video.duration) return reply('blocked')
    video.currentTime = action
    return reply('sent')
}
return reply('video',{id,time:video.currentTime,duration:video.duration,paused:video.paused,rate:video.playbackRate})
