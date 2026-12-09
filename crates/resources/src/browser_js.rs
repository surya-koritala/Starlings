//! Page functions shared by the browser drivers. Each runs with the element
//! as `this`.

/// Reads the DOM facts the kernel's action classifier needs. Runs with the
/// element as `this`.
pub(crate) const FACTS_FUNCTION: &str = r#"function() {
  const el = this;
  const attr = (node, name) => (node && node.getAttribute && node.getAttribute(name)) || '';
  const cut = (text, n) => String(text || '').replace(/\s+/g, ' ').trim().slice(0, n);
  const tag = (el.tagName || '').toLowerCase();
  const form = el.form || (el.closest ? el.closest('form') : null);
  const type = (attr(el, 'type') || (tag === 'button' ? 'submit' : '')).toLowerCase();
  const submitTypes = ['submit', 'image'];
  const isSubmitControl = !!form && (
    (tag === 'button' && submitTypes.concat(['']).includes((attr(el, 'type') || '').toLowerCase())) ||
    (tag === 'input' && submitTypes.includes(type)));
  let method = '';
  let action = '';
  let hasPassword = false;
  let hasPayment = false;
  let submitLabel = '';
  if (form) {
    method = (attr(el, 'formmethod') || attr(form, 'method') || 'get').toLowerCase();
    try {
      action = new URL(attr(el, 'formaction') || attr(form, 'action') || '', document.baseURI).href;
    } catch (_) { action = ''; }
    const fields = Array.from(form.elements || []).slice(0, 200);
    hasPassword = fields.some(f => (attr(f, 'type') || '').toLowerCase() === 'password');
    hasPayment = fields.some(f => /(^|\s)cc-(number|csc|exp|exp-month|exp-year)(\s|$)/
      .test((attr(f, 'autocomplete') || '').toLowerCase()));
    submitLabel = cut(fields
      .filter(f => {
        const t = (attr(f, 'type') || '').toLowerCase();
        const n = (f.tagName || '').toLowerCase();
        return (n === 'button' && (t === '' || t === 'submit')) || (n === 'input' && submitTypes.includes(t));
      })
      .map(f => [f.innerText, f.value, attr(f, 'aria-label'), attr(f, 'name'), attr(f, 'id')].join(' '))
      .join(' | '), 400);
  }
  let href = '';
  if (tag === 'a' || tag === 'area') {
    try { href = attr(el, 'href') ? new URL(attr(el, 'href'), document.baseURI).href : ''; }
    catch (_) { href = ''; }
  }
  return {
    tag: tag,
    input_type: tag === 'input' || tag === 'button' ? type : '',
    name_attr: cut(attr(el, 'name'), 120),
    id_attr: cut(attr(el, 'id'), 120),
    autocomplete: cut(attr(el, 'autocomplete'), 120).toLowerCase(),
    placeholder: cut(attr(el, 'placeholder'), 200),
    label_text: cut([attr(el, 'aria-label'), attr(el, 'title'),
      (tag === 'input' && ['submit', 'button', 'reset'].includes(type)) ? el.value : '',
      (tag === 'input' || tag === 'textarea' || tag === 'select') ? '' : el.innerText].join(' | '), 400),
    href: href.slice(0, 2048),
    download: (tag === 'a' || tag === 'area') && el.hasAttribute('download'),
    in_form: !!form,
    form_action: action.slice(0, 2048),
    form_method: method,
    submits_form: isSubmitControl,
    form_has_password: hasPassword,
    form_has_payment: hasPayment,
    form_submit_label: submitLabel,
    editable: !!el.isContentEditable
  };
}"#;

/// Visible text of the element (a field's value, never a password's).
pub(crate) const TEXT_FUNCTION: &str = r#"function(limit) {
  let text = this.innerText;
  if (!text && 'value' in this && typeof this.value === 'string' &&
      (this.getAttribute('type') || '').toLowerCase() !== 'password') text = this.value;
  if (!text) text = this.textContent || '';
  return String(text).slice(0, limit);
}"#;
