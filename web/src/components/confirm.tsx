import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react';
import { createPortal } from 'react-dom';
import { useApp } from '../app/context';

export interface ConfirmOptions {
  title?: string;
  message: string;
  confirmLabel?: string;
  cancelLabel?: string;
  danger?: boolean;
}

export interface PromptOptions extends ConfirmOptions {
  label?: string;
  inputType?: 'text' | 'password';
  placeholder?: string;
  defaultValue?: string;
}

type DialogRequest =
  | ({ kind: 'confirm'; resolve: (value: boolean) => void } & ConfirmOptions)
  | ({ kind: 'prompt'; resolve: (value: string | null) => void } & PromptOptions);

type Opener = (request: Omit<DialogRequest, 'resolve'>) => Promise<boolean | string | null>;

let opener: Opener | null = null;

function registerOpener(fn: Opener) {
  opener = fn;
  return () => {
    if (opener === fn) opener = null;
  };
}

export async function confirmDialog(options: string | ConfirmOptions): Promise<boolean> {
  const opts = typeof options === 'string' ? { message: options } : options;
  if (!opener) return window.confirm(opts.message);
  const res = await opener({ kind: 'confirm', ...opts });
  return res === true;
}

export async function promptDialog(options: PromptOptions): Promise<string | null> {
  if (!opener) return window.prompt(options.message, options.defaultValue);
  const res = await opener({ kind: 'prompt', ...options });
  return typeof res === 'string' ? res : null;
}

export function ConfirmHost() {
  const { t } = useApp();
  const [request, setRequest] = useState<DialogRequest | null>(null);
  const [value, setValue] = useState('');
  const [openCount, setOpenCount] = useState(0);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const confirmRef = useRef<HTMLButtonElement | null>(null);
  const cancelRef = useRef<HTMLButtonElement | null>(null);
  const previousFocus = useRef<HTMLElement | null>(null);

  const open: Opener = useCallback((next) => new Promise((resolve) => {
    setRequest({ ...next, resolve } as DialogRequest);
    setOpenCount((n) => n + 1);
  }), []);

  useEffect(() => registerOpener(open), [open]);

  useEffect(() => {
    if (!request) return;
    previousFocus.current = document.activeElement as HTMLElement | null;
    if (request.kind === 'prompt') {
      setValue(request.defaultValue || '');
      window.setTimeout(() => inputRef.current?.focus(), 0);
    } else {
      window.setTimeout(() => {
        if (request.danger) cancelRef.current?.focus();
        else confirmRef.current?.focus();
      }, 0);
    }
    return () => {
      previousFocus.current?.focus?.();
    };
  }, [openCount, request]);

  if (!request) return null;

  function close(result: boolean | string | null) {
    if (!request) return;
    if (request.kind === 'confirm') request.resolve(result === true);
    else request.resolve(typeof result === 'string' ? result : null);
    setRequest(null);
  }

  function submit(e: FormEvent) {
    e.preventDefault();
    if (!request) return;
    if (request.kind === 'prompt') close(value);
    else close(true);
  }

  function onKeyDown(e: React.KeyboardEvent<HTMLDivElement>) {
    if (e.key === 'Escape') {
      e.preventDefault();
      close(null);
      return;
    }
    if (e.key !== 'Tab') return;
    const nodes = Array.from(dialogRef.current?.querySelectorAll<HTMLElement>(
      'button:not([disabled]), input:not([disabled]), [href], select:not([disabled]), textarea:not([disabled])',
    ) || []);
    if (nodes.length === 0) return;
    const first = nodes[0];
    const last = nodes[nodes.length - 1];
    if (e.shiftKey && document.activeElement === first) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && document.activeElement === last) {
      e.preventDefault();
      first.focus();
    }
  }

  const title = request.title || (request.kind === 'prompt' ? t('common.input') : t('common.confirm'));
  const danger = Boolean(request.danger);
  return createPortal(
    <div
      className="modal-backdrop"
      onMouseDown={(e) => { if (e.target === e.currentTarget) close(null); }}
    >
      <div
        ref={dialogRef}
        className="modal-card"
        role="dialog"
        aria-modal="true"
        aria-labelledby="confirm-dialog-title"
        aria-describedby="confirm-dialog-message"
        onKeyDown={onKeyDown}
      >
        <h2 id="confirm-dialog-title">{title}</h2>
        <p id="confirm-dialog-message" className="modal-message">{request.message}</p>
        <form onSubmit={submit}>
          {request.kind === 'prompt' && (
            <label className="field">
              <span>{request.label || request.message}</span>
              <input
                ref={inputRef}
                type={request.inputType || 'text'}
                value={value}
                placeholder={request.placeholder}
                autoComplete={request.inputType === 'password' ? 'new-password' : 'off'}
                onChange={(e) => setValue(e.target.value)}
              />
            </label>
          )}
          <div className="modal-actions">
            <button
              ref={cancelRef}
              type="button"
              className="btn"
              onClick={() => close(null)}
            >
              {request.cancelLabel || t('common.cancel')}
            </button>
            <button
              ref={confirmRef}
              type="submit"
              className={`btn ${danger ? 'btn-danger' : 'btn-primary'}`}
            >
              {request.confirmLabel || t('common.confirm')}
            </button>
          </div>
        </form>
      </div>
    </div>,
    document.body,
  );
}
