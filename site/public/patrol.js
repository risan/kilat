// Counts visits only on the live site, so a local preview never contacts the real server.
if (location.hostname === 'kilat.risanb.com') {
  const script = document.createElement('script');
  script.src = 'https://patrol.risanb.com/script.js';
  script.dataset.site = location.hostname;

  if (document.currentScript.hasAttribute('data-missing')) {
    script.dataset.missing = '';
  }

  document.head.append(script);
}
