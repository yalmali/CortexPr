import { createRoot } from 'react-dom/client';
import App from './App';
import { I18nProvider } from './i18n';
import { ToastProvider } from './toast';
import './styles.css';

const container = document.getElementById('root');
if (!container) {
  throw new Error('Root element #root was not found');
}

// StrictMode is intentionally omitted: the WebGL brain engine manages its own
// lifecycle and disposes idempotently, but avoiding the dev double-mount keeps
// shader compilation fast.
createRoot(container).render(
  <I18nProvider>
    <ToastProvider>
      <App />
    </ToastProvider>
  </I18nProvider>,
);
