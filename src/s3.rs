//! The S3 bucket backups are uploaded to. Wings uploads and downloads through presigned URLs; the panel's own calls
//! (starting, finishing and aborting multipart uploads, deleting objects) use them too, so everything goes through the
//! framework's HTTP client.

use hmac::{Hmac, KeyInit, Mac};
use laravel::http::client::{self, PendingRequest};
use laravel::prelude::*;
use laravel::time::Timestamp;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use sha2::{Digest, Sha256};
use url::Url;

use crate::config::backups::Backups;

/// Everything but RFC 3986's unreserved characters, as SigV4 requires.
const QUERY: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');
/// The same, keeping the slashes between a key's segments.
const PATH: &AsciiSet = &QUERY.remove(b'/');

#[derive(Debug, Clone)]
pub struct Bucket {
    name: String,
    region: String,
    key: String,
    secret: String,
    session_token: Option<String>,
    endpoint: Url,
    path_style: bool,
    storage_class: Option<String>,
}

/// One part Wings uploaded, as it reports it.
#[derive(Debug, Clone)]
pub struct UploadedPart {
    pub etag: String,
    pub part_number: u32,
}

impl Bucket {
    /// The backup bucket from the configuration, or a 503 saying what's missing.
    pub fn from_config(config: &Backups) -> laravel::Result<Self> {
        let missing = || {
            laravel::abort_with(
                503,
                "S3 backups aren't set up: the bucket or its credentials are missing.",
            )
        };
        let (Some(name), Some(key), Some(secret)) = (&config.s3_bucket, &config.s3_key, &config.s3_secret) else {
            return Err(missing());
        };
        let endpoint = match &config.s3_endpoint {
            Some(endpoint) => endpoint.clone(),
            None => format!("https://s3.{}.amazonaws.com", config.s3_region),
        };
        let endpoint = Url::parse(&endpoint)
            .map_err(|_| laravel::abort_with(503, "S3 backups aren't set up: AWS_ENDPOINT isn't a URL."))?;

        Ok(Self {
            name: name.clone(),
            region: config.s3_region.clone(),
            key: key.clone(),
            secret: secret.clone(),
            session_token: config.s3_session_token.clone(),
            endpoint,
            path_style: config.s3_path_style,
            storage_class: config.s3_storage_class.clone(),
        })
    }

    /// The object's URL, without a query.
    fn object_url(&self, key: &str) -> Url {
        let mut url = self.endpoint.clone();
        let key = utf8_percent_encode(key.trim_start_matches('/'), PATH);
        if self.path_style {
            let base = url.path().trim_end_matches('/').to_owned();
            url.set_path(&format!("{base}/{}/{key}", utf8_percent_encode(&self.name, QUERY)));
        } else {
            let host = format!("{}.{}", self.name, url.host_str().unwrap_or_default());
            let _ = url.set_host(Some(&host));
            url.set_path(&format!("/{key}"));
        }
        url
    }

    /// A URL anyone holding it can use for `method` on the object until it expires. `headers` are signed, so the
    /// request has to send them as given.
    pub fn presign(
        &self,
        method: &str,
        key: &str,
        query: &[(&str, &str)],
        headers: &[(&str, &str)],
        expires_in: i64,
        at: Timestamp,
    ) -> String {
        let url = self.object_url(key);
        let host = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };
        let datetime = at.strftime("%Y%m%dT%H%M%SZ").to_string();
        let scope = format!("{}/{}/s3/aws4_request", &datetime[..8], self.region);

        let mut headers: Vec<(String, String)> = headers
            .iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
            .chain([("host".to_owned(), host)])
            .collect();
        headers.sort();
        let signed_headers = headers
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(";");

        let mut params: Vec<(String, String)> = query
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .chain([
                ("X-Amz-Algorithm".to_owned(), "AWS4-HMAC-SHA256".to_owned()),
                ("X-Amz-Credential".to_owned(), format!("{}/{scope}", self.key)),
                ("X-Amz-Date".to_owned(), datetime.clone()),
                ("X-Amz-Expires".to_owned(), expires_in.to_string()),
                ("X-Amz-SignedHeaders".to_owned(), signed_headers.clone()),
            ])
            .chain(
                self.session_token
                    .iter()
                    .map(|token| ("X-Amz-Security-Token".to_owned(), token.clone())),
            )
            .map(|(name, value)| {
                (
                    utf8_percent_encode(&name, QUERY).to_string(),
                    utf8_percent_encode(&value, QUERY).to_string(),
                )
            })
            .collect();
        params.sort();
        let query = params
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("&");

        let canonical_headers: String = headers
            .iter()
            .map(|(name, value)| format!("{name}:{value}\n"))
            .collect();
        let canonical_request = format!(
            "{method}\n{}\n{query}\n{canonical_headers}\n{signed_headers}\nUNSIGNED-PAYLOAD",
            url.path()
        );
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{datetime}\n{scope}\n{}",
            hex::encode(Sha256::digest(canonical_request.as_bytes()))
        );

        let mut key = hmac(format!("AWS4{}", self.secret).as_bytes(), &datetime[..8]);
        for part in [self.region.as_str(), "s3", "aws4_request"] {
            key = hmac(&key, part);
        }
        let signature = hex::encode(hmac(&key, &string_to_sign));

        format!(
            "{}?{query}&X-Amz-Signature={signature}",
            url.as_str().trim_end_matches('?')
        )
    }

    /// A URL to download the object.
    pub fn download_url(&self, key: &str, expires_in: i64) -> String {
        self.presign("GET", key, &[], &[], expires_in, Timestamp::now())
    }

    /// Starts a multipart upload and returns its id.
    pub async fn create_multipart_upload(&self, key: &str) -> Result<String, client::Error> {
        let mut headers = vec![("Content-Type", "application/x-gzip")];
        if let Some(class) = &self.storage_class {
            headers.push(("x-amz-storage-class", class.as_str()));
        }
        let url = self.presign("POST", key, &[("uploads", "")], &headers, 300, Timestamp::now());
        let mut request = s3();
        for (name, value) in &headers {
            request = request.header(name, *value);
        }
        let response = request.post(url).await?;

        Ok(xml_value(&response.text(), "UploadId").unwrap_or_default())
    }

    /// A URL Wings PUTs one part to.
    pub fn upload_part_url(&self, key: &str, upload_id: &str, part_number: u64, expires_in: i64) -> String {
        let part_number = part_number.to_string();
        self.presign(
            "PUT",
            key,
            &[("partNumber", &part_number), ("uploadId", upload_id)],
            &[],
            expires_in,
            Timestamp::now(),
        )
    }

    /// Joins the uploaded parts into the object.
    pub async fn complete_multipart_upload(
        &self,
        key: &str,
        upload_id: &str,
        parts: &[UploadedPart],
    ) -> Result<(), client::Error> {
        let mut parts = parts.to_vec();
        parts.sort_by_key(|part| part.part_number);
        let body: String = parts
            .iter()
            .map(|part| {
                format!(
                    "<Part><ETag>{}</ETag><PartNumber>{}</PartNumber></Part>",
                    escape_xml(&part.etag),
                    part.part_number
                )
            })
            .collect();
        let url = self.presign("POST", key, &[("uploadId", upload_id)], &[], 300, Timestamp::now());
        let response = s3()
            .body(
                format!("<CompleteMultipartUpload>{body}</CompleteMultipartUpload>"),
                "application/xml",
            )
            .post(url)
            .await?;
        // S3 can answer 200 and still have failed, with the error in the body.
        if response.text().contains("<Error>") {
            return Err(client::Error::Status(Box::new(response)));
        }

        Ok(())
    }

    /// Throws away an unfinished upload's parts.
    pub async fn abort_multipart_upload(&self, key: &str, upload_id: &str) -> Result<(), client::Error> {
        let url = self.presign("DELETE", key, &[("uploadId", upload_id)], &[], 300, Timestamp::now());
        s3().delete(url).await?;

        Ok(())
    }

    /// Deletes the object. Deleting one that's already gone succeeds.
    pub async fn delete_object(&self, key: &str) -> Result<(), client::Error> {
        let url = self.presign("DELETE", key, &[], &[], 300, Timestamp::now());
        match s3().delete(url).await {
            Err(client::Error::Status(response)) if response.status().as_u16() == 404 => Ok(()),
            result => result.map(|_| ()),
        }
    }
}

/// The response for a failed request to the bucket.
pub fn error(error: client::Error) -> laravel::Error {
    tracing::warn!(%error, "a request to the backup bucket failed");
    match &error {
        client::Error::Status(response) => {
            let code = xml_value(&response.text(), "Code");
            laravel::abort_with(
                502,
                match code {
                    Some(code) => format!("The backup storage refused the request: {code}."),
                    None => "The backup storage refused the request.".to_owned(),
                },
            )
        }
        _ => laravel::abort_with(502, "Couldn't reach the backup storage."),
    }
}

fn s3() -> PendingRequest {
    PendingRequest::new().timeout(30.seconds()).ensure_successful()
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes keys of any length");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

/// The text of the first `<tag>` in an S3 response.
fn xml_value(body: &str, tag: &str) -> Option<String> {
    let start = body.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = start + body[start..].find(&format!("</{tag}>"))?;
    Some(
        body[start..end]
            .replace("&quot;", "\"")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&"),
    )
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bucket(endpoint: &str, path_style: bool) -> Bucket {
        Bucket {
            name: "examplebucket".to_owned(),
            region: "us-east-1".to_owned(),
            key: "AKIAIOSFODNN7EXAMPLE".to_owned(),
            secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".to_owned(),
            session_token: None,
            endpoint: Url::parse(endpoint).unwrap(),
            path_style,
            storage_class: None,
        }
    }

    #[test]
    fn presigns_like_amazons_example() {
        // https://docs.aws.amazon.com/AmazonS3/latest/API/sigv4-query-string-auth.html
        let url = bucket("https://s3.amazonaws.com", false).presign(
            "GET",
            "test.txt",
            &[],
            &[],
            86400,
            "2013-05-24T00:00:00Z".parse().unwrap(),
        );

        assert_eq!(
            url,
            "https://examplebucket.s3.amazonaws.com/test.txt?X-Amz-Algorithm=AWS4-HMAC-SHA256\
             &X-Amz-Credential=AKIAIOSFODNN7EXAMPLE%2F20130524%2Fus-east-1%2Fs3%2Faws4_request\
             &X-Amz-Date=20130524T000000Z&X-Amz-Expires=86400&X-Amz-SignedHeaders=host\
             &X-Amz-Signature=aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404"
        );
    }

    #[test]
    fn path_style_keeps_the_endpoint_host_and_port() {
        let url = bucket("http://minio.local:9000", true).presign(
            "PUT",
            "server/backup.tar.gz",
            &[("partNumber", "2"), ("uploadId", "a b")],
            &[],
            60,
            "2026-01-01T00:00:00Z".parse().unwrap(),
        );

        assert!(url.starts_with("http://minio.local:9000/examplebucket/server/backup.tar.gz?"));
        assert!(url.contains("&partNumber=2&uploadId=a%20b"));
    }

    #[test]
    fn reads_values_from_s3_responses() {
        let body = "<InitiateMultipartUploadResult><Bucket>b</Bucket><UploadId>abc&amp;1</UploadId></InitiateMultipartUploadResult>";
        assert_eq!(xml_value(body, "UploadId").as_deref(), Some("abc&1"));
        assert_eq!(xml_value(body, "Missing"), None);
    }
}
