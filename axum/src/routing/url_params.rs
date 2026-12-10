use crate::util::PercentDecodedStr;
use http::Extensions;
use matchit::Params;
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct UrlParams {
    params: Vec<(Arc<str>, PercentDecodedStr)>,
    invalid_utf8: Vec<(usize, Arc<str>)>,
    inner_start: usize,
}

impl UrlParams {
    pub(crate) fn all(&self) -> Result<&[(Arc<str>, PercentDecodedStr)], &Arc<str>> {
        match self.invalid_utf8.first() {
            Some((_, key)) => Err(key),
            None => Ok(&self.params),
        }
    }

    pub(crate) fn inner(&self) -> Result<&[(Arc<str>, PercentDecodedStr)], &Arc<str>> {
        let params = self.params.get(self.inner_start..).expect(
            "Mismatch between url params and count of captures. This is a bug in axum. Please file an issue.",
        );

        match self
            .invalid_utf8
            .iter()
            .find(|(index, _)| *index >= self.inner_start)
        {
            Some((_, key)) => Err(key),
            None => Ok(params),
        }
    }
}

pub(super) fn insert_url_params(extensions: &mut Extensions, params: &Params<'_, '_>) {
    let current_params = extensions.get_mut::<UrlParams>();
    let params_start = current_params
        .as_ref()
        .map_or(0, |current| current.params.len());

    let mut new_params = Vec::new();
    let mut invalid_utf8 = Vec::new();

    for (key, value) in params
        .iter()
        .filter(|(key, _)| !key.starts_with(super::NEST_TAIL_PARAM))
        .filter(|(key, _)| !key.starts_with(super::FALLBACK_PARAM))
    {
        let key: Arc<str> = Arc::from(key);
        let value = match PercentDecodedStr::new(value) {
            Some(value) => value,
            None => {
                invalid_utf8.push((params_start + new_params.len(), Arc::clone(&key)));
                // Keep capture offsets aligned; `all` and `inner` never expose this placeholder.
                PercentDecodedStr::new("").expect("empty string is valid UTF-8")
            }
        };
        new_params.push((key, value));
    }

    match current_params {
        Some(current) => {
            current.params.extend(new_params);
            current.invalid_utf8.extend(invalid_utf8);
        }
        None => {
            extensions.insert(UrlParams {
                params: new_params,
                invalid_utf8,
                inner_start: 0,
            });
        }
    }
}

pub(super) fn advance_inner_start(extensions: &mut Extensions, count: usize) {
    if let Some(params) = extensions.get_mut::<UrlParams>() {
        params.inner_start += count;
    }
}
