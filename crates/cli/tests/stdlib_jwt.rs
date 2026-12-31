//! `std:jwt`, unpadded base64url and the SHA-384 and HMAC functions under them.
//!
//! The expected values come from the RFC 7515 and RFC 8037 appendices, from Python's `hmac` and
//! `hashlib` (HS256, HS384, HS512, SHA-384) and from the `openssl` command line (RS256, ES256,
//! EdDSA); none was produced by the module under test.

use std::process::Command;

fn check(name: &str, source: &str, expected: &str) {
    let dir = std::env::temp_dir().join(format!("guion-jwt-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.gu"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(&dir)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
}

/// RFC 7515 appendices A.1 (the RFC 7519 section 3.1 example), A.2 and A.3, and RFC 8037
/// appendix A.4, whose payload is not JSON: a good signature is followed by `E_JWT_MALFORMED`.
#[test]
fn the_rfc_examples() {
    check(
        "the_rfc_examples",
        r####"import "std:jwt"
import "std:crypto"
import "std:encoding"
import "std:json"
import "std:types"

fn key_of(source: Text) -> JwtKey:
    match json_parse(source):
        Ok(value):
            return unwrap(jwt_key_from_jwk(value))
        Err(problem):
            return jwt_hmac_key(bytes_from_text(""))

fn say(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK " + token.algorithm + " " + json_stringify(token.claims))
        Err(problem):
            print(problem.code)

fn code_of(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK")
        Err(problem):
            print(problem.code)

fn signed(result: Result[Text, StdError]) -> Unit:
    match result:
        Ok(token):
            print(token)
        Err(problem):
            print(problem.code)

fn secret() -> Bytes:
    return unwrap(hex_decode("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f"))

fn main() -> Int:
    let a1 = key_of("{\"kty\":\"oct\",\"k\":\"AyM1SysPpbyDfgZld3umj1qzKObwVMkoqQ-EstJQLr_T-1qS0gZH75aKtMN3Yj0iPS4hcgUuTwjAzZr1Z9CAow\"}")
    say(jwt_verify("eyJ0eXAiOiJKV1QiLA0KICJhbGciOiJIUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk", ["HS256"], a1, jwt_checks(1300819000, issuer="joe")))
    code_of(jwt_verify("eyJ0eXAiOiJKV1QiLA0KICJhbGciOiJIUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk", ["HS256"], a1, jwt_checks(1300819380)))
    code_of(jwt_verify("eyJ0eXAiOiJKV1QiLA0KICJhbGciOiJIUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk", ["HS256"], a1, jwt_checks(1300819400, leeway=60)))
    code_of(jwt_verify("eyJ0eXAiOiJKV1QiLA0KICJhbGciOiJIUzI1NiJ9.eyJAc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk", ["HS256"], a1, jwt_checks(1300819000)))
    code_of(jwt_verify("eyJ0eXAiOiJKV1QiLA0KICJhbGciOiJIUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.dBjAtJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk", ["HS256"], a1, jwt_checks(1300819000)))
    let a2 = key_of("{\"kty\":\"RSA\",\"n\":\"ofgWCuLjybRlzo0tZWJjNiuSfb4p4fAkd_wWJcyQoTbji9k0l8W26mPddxHmfHQp-Vaw-4qPCJrcS2mJPMEzP1Pt0Bm4d4QlL-yRT-SFd2lZS-pCgNMsD1W_YpRPEwOWvG6b32690r2jZ47soMZo9wGzjb_7OMg0LOL-bSf63kpaSHSXndS5z5rexMdbBYUsLA9e-KXBdQOS-UTo7WTBEMa2R2CapHg665xsmtdVMTBQY4uDZlxvb3qCo5ZwKh9kG4LT6_I5IhlJH7aGhyxXFvUK-DWNmoudF8NAco9_h9iaGNj8q2ethFkMLs91kzk2PAcDTW9gb54h4FRWyuXpoQ\",\"e\":\"AQAB\",\"d\":\"Eq5xpGnNCivDflJsRQBXHx1hdR1k6Ulwe2JZD50LpXyWPEAeP88vLNO97IjlA7_GQ5sLKMgvfTeXZx9SE-7YwVol2NXOoAJe46sui395IW_GO-pWJ1O0BkTGoVEn2bKVRUCgu-GjBVaYLU6f3l9kJfFNS3E0QbVdxzubSu3Mkqzjkn439X0M_V51gfpRLI9JYanrC4D4qAdGcopV_0ZHHzQlBjudU2QvXt4ehNYTCBr6XCLQUShb1juUO1ZdiYoFaFQT5Tw8bGUl_x_jTj3ccPDVZFD9pIuhLhBOneufuBiB4cS98l2SR_RQyGWSeWjnczT0QU91p1DhOVRuOopznQ\",\"p\":\"4BzEEOtIpmVdVEZNCqS7baC4crd0pqnRH_5IB3jw3bcxGn6QLvnEtfdUdiYrqBdss1l58BQ3KhooKeQTa9AB0Hw_Py5PJdTJNPY8cQn7ouZ2KKDcmnPGBY5t7yLc1QlQ5xHdwW1VhvKn-nXqhJTBgIPgtldC-KDV5z-y2XDwGUc\",\"q\":\"uQPEfgmVtjL0Uyyx88GZFF1fOunH3-7cepKmtH4pxhtCoHqpWmT8YAmZxaewHgHAjLYsp1ZSe7zFYHj7C6ul7TjeLQeZD_YwD66t62wDmpe_HlB-TnBA-njbglfIsRLtXlnDzQkv5dTltRJ11BKBBypeeF6689rjcJIDEz9RWdc\",\"dp\":\"BwKfV3Akq5_MFZDFZCnW-wzl-CCo83WoZvnLQwCTeDv8uzluRSnm71I3QCLdhrqE2e9YkxvuxdBfpT_PI7Yz-FOKnu1R6HsJeDCjn12Sk3vmAktV2zb34MCdy7cpdTh_YVr7tss2u6vneTwrA86rZtu5Mbr1C1XsmvkxHQAdYo0\",\"dq\":\"h_96-mK1R_7glhsum81dZxjTnYynPbZpHziZjeeHcXYsXaaMwkOlODsWa7I9xXDoRwbKgB719rrmI2oKr6N3Do9U0ajaHF-NKJnwgjMd2w9cjz3_-kyNlxAr2v4IKhGNpmM5iIgOS1VZnOZ68m6_pbLBSp3nssTdlqvd0tIiTHU\",\"qi\":\"IYd7DHOhrWvxkwPQsRM2tOgrjbcrfvtQJipd-DlcxyVuuM9sQLdgjVk2oy26F0EmpScGLq2MowX7fhd_QJQ3ydy5cY7YIBi87w93IKLEdfnbJtoOPLUW0ITrJReOgo1cq9SbsxYawBgfp_gh6A5603k2-ZQwVK0JKSHuLFkuQ3U\"}")
    say(jwt_verify("eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.cC4hiUPoj9Eetdgtv3hF80EGrhuB__dzERat0XF9g2VtQgr9PJbu3XOiZj5RZmh7AAuHIm4Bh-0Qc_lF5YKt_O8W2Fp5jujGbds9uJdbF9CUAr7t1dnZcAcQjbKBYNX4BAynRFdiuB--f_nZLgrnbyTyWzO75vRK5h6xBArLIARNPvkSjtQBMHlb1L07Qe7K0GarZRmB_eSN9383LcOLn6_dO--xi12jzDwusC-eOkHWEsqtFZESc6BfI7noOPqvhJ1phCnvWh6IeYI2w9QOYEUipUTI8np6LbgGY9Fs98rqVt5AXLIhWkWywlVmtVrBp0igcN_IoypGlUPQGe77Rw", ["RS256"], a2, jwt_checks(1300819000, issuer="joe")))
    code_of(jwt_verify("eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.cC4hiUPoj9Eetdgtv3hF80EGrhuB__dzERat0XF9g2VtQgr9PJbu3XOiZj5RZmh7AAuHIm4Bh-0Qc_lF5YKt_O8W2Fp5jujGbds9uJdbF9CUAr7t1dnZcAcQjbKBYNX4BAynRFdiuB--f_nZLgrnbyTyWzO75vRK5h6xBArLIARNPvkSjtQBMHlb1L07Qe7K0GarZRmB_eSN9383LcOLn6_dO--xi12jzDwusC-eOkHWEsqtFZESc6BfI7noOPqvhJ1phCnvWh6IeYI2w9QOYEUipUTI8np6LbgGY9Fs98rqVt5AXLIhWkWywlVmtVrBp0igcN_IoypGlUPQGe77Rw", ["RS256"], a2, jwt_checks(1300819380)))
    code_of(jwt_verify("eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.cC4hiUPoj9Eetdgtv3hF80EGrhuB__dzERat0XF9g2VtQgr9PJbu3XOiZj5RZmh7AAuHIm4Bh-0Qc_lF5YKt_O8W2Fp5jujGbds9uJdbF9CUAr7t1dnZcAcQjbKBYNX4BAynRFdiuB--f_nZLgrnbyTyWzO75vRK5h6xBArLIARNPvkSjtQBMHlb1L07Qe7K0GarZRmB_eSN9383LcOLn6_dO--xi12jzDwusC-eOkHWEsqtFZESc6BfI7noOPqvhJ1phCnvWh6IeYI2w9QOYEUipUTI8np6LbgGY9Fs98rqVt5AXLIhWkWywlVmtVrBp0igcN_IoypGlUPQGe77Rw", ["RS256"], a2, jwt_checks(1300819400, leeway=60)))
    code_of(jwt_verify("eyJhbGciOiJSUzI1NiJ9.eyJAc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.cC4hiUPoj9Eetdgtv3hF80EGrhuB__dzERat0XF9g2VtQgr9PJbu3XOiZj5RZmh7AAuHIm4Bh-0Qc_lF5YKt_O8W2Fp5jujGbds9uJdbF9CUAr7t1dnZcAcQjbKBYNX4BAynRFdiuB--f_nZLgrnbyTyWzO75vRK5h6xBArLIARNPvkSjtQBMHlb1L07Qe7K0GarZRmB_eSN9383LcOLn6_dO--xi12jzDwusC-eOkHWEsqtFZESc6BfI7noOPqvhJ1phCnvWh6IeYI2w9QOYEUipUTI8np6LbgGY9Fs98rqVt5AXLIhWkWywlVmtVrBp0igcN_IoypGlUPQGe77Rw", ["RS256"], a2, jwt_checks(1300819000)))
    code_of(jwt_verify("eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.cC4AiUPoj9Eetdgtv3hF80EGrhuB__dzERat0XF9g2VtQgr9PJbu3XOiZj5RZmh7AAuHIm4Bh-0Qc_lF5YKt_O8W2Fp5jujGbds9uJdbF9CUAr7t1dnZcAcQjbKBYNX4BAynRFdiuB--f_nZLgrnbyTyWzO75vRK5h6xBArLIARNPvkSjtQBMHlb1L07Qe7K0GarZRmB_eSN9383LcOLn6_dO--xi12jzDwusC-eOkHWEsqtFZESc6BfI7noOPqvhJ1phCnvWh6IeYI2w9QOYEUipUTI8np6LbgGY9Fs98rqVt5AXLIhWkWywlVmtVrBp0igcN_IoypGlUPQGe77Rw", ["RS256"], a2, jwt_checks(1300819000)))
    let a3 = key_of("{\"kty\":\"EC\",\"crv\":\"P-256\",\"x\":\"f83OJ3D2xF1Bg8vub9tLe1gHMzV76e8Tus9uPHvRVEU\",\"y\":\"x_FEzRu9m36HLN_tue659LNpXW6pCyStikYjKIWI5a0\",\"d\":\"jpsQnnGQmL-YBIffH1136cspYG6-0iY7X1fCE9-E9LI\"}")
    say(jwt_verify("eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.DtEhU3ljbEg8L38VWAfUAqOyKAM6-Xx-F4GawxaepmXFCgfTjDxw5djxLa8ISlSApmWQxfKTUJqPP3-Kg6NU1Q", ["ES256"], a3, jwt_checks(1300819000, issuer="joe")))
    code_of(jwt_verify("eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.DtEhU3ljbEg8L38VWAfUAqOyKAM6-Xx-F4GawxaepmXFCgfTjDxw5djxLa8ISlSApmWQxfKTUJqPP3-Kg6NU1Q", ["ES256"], a3, jwt_checks(1300819380)))
    code_of(jwt_verify("eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.DtEhU3ljbEg8L38VWAfUAqOyKAM6-Xx-F4GawxaepmXFCgfTjDxw5djxLa8ISlSApmWQxfKTUJqPP3-Kg6NU1Q", ["ES256"], a3, jwt_checks(1300819400, leeway=60)))
    code_of(jwt_verify("eyJhbGciOiJFUzI1NiJ9.eyJAc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.DtEhU3ljbEg8L38VWAfUAqOyKAM6-Xx-F4GawxaepmXFCgfTjDxw5djxLa8ISlSApmWQxfKTUJqPP3-Kg6NU1Q", ["ES256"], a3, jwt_checks(1300819000)))
    code_of(jwt_verify("eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.DtEAU3ljbEg8L38VWAfUAqOyKAM6-Xx-F4GawxaepmXFCgfTjDxw5djxLa8ISlSApmWQxfKTUJqPP3-Kg6NU1Q", ["ES256"], a3, jwt_checks(1300819000)))
    let ed = key_of("{\"kty\":\"OKP\",\"crv\":\"Ed25519\",\"d\":\"nWGxne_9WmC6hEr0kuwsxERJxWl7MmkZcDusAxyuf2A\",\"x\":\"11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo\"}")
    code_of(jwt_verify("eyJhbGciOiJFZERTQSJ9.RXhhbXBsZSBvZiBFZDI1NTE5IHNpZ25pbmc.hgyY0il_MGCjP0JzlnLWG1PPOt7-09PGcvMg3AIbQR6dWbhijcNR4ki4iylGjg5BhVsPt9g7sVvpAr_MuM0KAg", ["EdDSA"], ed, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJFZERTQSJ9.RXhhbXBsZSBvZiBFZDI1NTE5IHNpZ25pbmc.hgyA0il_MGCjP0JzlnLWG1PPOt7-09PGcvMg3AIbQR6dWbhijcNR4ki4iylGjg5BhVsPt9g7sVvpAr_MuM0KAg", ["EdDSA"], ed, jwt_checks(0)))
    return 0
"####,
        r####"OK HS256 {"exp":1300819380,"http://example.com/is_root":true,"iss":"joe"}
E_JWT_EXPIRED
OK
E_JWT_SIGNATURE
E_JWT_SIGNATURE
OK RS256 {"exp":1300819380,"http://example.com/is_root":true,"iss":"joe"}
E_JWT_EXPIRED
OK
E_JWT_SIGNATURE
E_JWT_SIGNATURE
OK ES256 {"exp":1300819380,"http://example.com/is_root":true,"iss":"joe"}
E_JWT_EXPIRED
OK
E_JWT_SIGNATURE
E_JWT_SIGNATURE
E_JWT_MALFORMED
E_JWT_SIGNATURE
"####,
    );
}

/// HS tokens made with Python's `hmac` and `hashlib`; `jwt_sign` writes the same bytes.
#[test]
fn tokens_from_python_hmac_verify_and_are_reproduced() {
    check(
        "tokens_from_python_hmac_verify_and_are_reproduced",
        r####"import "std:jwt"
import "std:crypto"
import "std:encoding"
import "std:json"
import "std:types"

fn key_of(source: Text) -> JwtKey:
    match json_parse(source):
        Ok(value):
            return unwrap(jwt_key_from_jwk(value))
        Err(problem):
            return jwt_hmac_key(bytes_from_text(""))

fn say(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK " + token.algorithm + " " + json_stringify(token.claims))
        Err(problem):
            print(problem.code)

fn code_of(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK")
        Err(problem):
            print(problem.code)

fn signed(result: Result[Text, StdError]) -> Unit:
    match result:
        Ok(token):
            print(token)
        Err(problem):
            print(problem.code)

fn secret() -> Bytes:
    return unwrap(hex_decode("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f"))

fn main() -> Int:
    let claims = unwrap(json_parse("{\"aud\":[\"api\",\"web\"],\"exp\":1700003600,\"iat\":1700000000,\"iss\":\"https://issuer.example\",\"name\":\"Ada Lovelace é\",\"nbf\":1700000000,\"sub\":\"ada\"}"))
    let shared = jwt_hmac_key(secret())
    say(jwt_verify("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.zUGjL2U0z72CHrCexy3eXHQqPOGZOgrXiW-J4RnJKw8", ["HS256"], shared, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.zUGAL2U0z72CHrCexy3eXHQqPOGZOgrXiW-J4RnJKw8", ["HS256"], shared, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    signed(jwt_sign(claims, "HS256", shared))
    say(jwt_verify("eyJhbGciOiJIUzM4NCIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.qzkk_3qnOI-YxiBUyccyoNKwhJSZFcUnq6F1n-5SpeLJYbrhCel3prq0_z9stD-7", ["HS384"], shared, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJIUzM4NCIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.qzkA_3qnOI-YxiBUyccyoNKwhJSZFcUnq6F1n-5SpeLJYbrhCel3prq0_z9stD-7", ["HS384"], shared, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    signed(jwt_sign(claims, "HS384", shared))
    say(jwt_verify("eyJhbGciOiJIUzUxMiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.jEXUnl65SWLJzeihkvoTkX_tuL8PCHQCZyRh1He99Aj-N8CdDFYTz-c72fMSHWpvZ8hj5NNaKOBLubNVd5Ad2A", ["HS512"], shared, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJIUzUxMiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.jEXAnl65SWLJzeihkvoTkX_tuL8PCHQCZyRh1He99Aj-N8CdDFYTz-c72fMSHWpvZ8hj5NNaKOBLubNVd5Ad2A", ["HS512"], shared, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    signed(jwt_sign(claims, "HS512", shared))
    var long: List[Int] = []
    for n in range(200):
        set long = list_push(long, n)
    code_of(jwt_verify("eyJhbGciOiJIUzM4NCIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.6MT8R090wkKJ2wmR-RqTsmb8V7eaRk9hOBq4H5s288z8dGOdaRWHdtFj-ND_oX8L", ["HS384"], jwt_hmac_key(bytes_from_ints(long)), jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    return 0
"####,
        r####"OK HS256 {"aud":["api","web"],"exp":1700003600,"iat":1700000000,"iss":"https://issuer.example","name":"Ada Lovelace é","nbf":1700000000,"sub":"ada"}
E_JWT_SIGNATURE
eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.zUGjL2U0z72CHrCexy3eXHQqPOGZOgrXiW-J4RnJKw8
OK HS384 {"aud":["api","web"],"exp":1700003600,"iat":1700000000,"iss":"https://issuer.example","name":"Ada Lovelace é","nbf":1700000000,"sub":"ada"}
E_JWT_SIGNATURE
eyJhbGciOiJIUzM4NCIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.qzkk_3qnOI-YxiBUyccyoNKwhJSZFcUnq6F1n-5SpeLJYbrhCel3prq0_z9stD-7
OK HS512 {"aud":["api","web"],"exp":1700003600,"iat":1700000000,"iss":"https://issuer.example","name":"Ada Lovelace é","nbf":1700000000,"sub":"ada"}
E_JWT_SIGNATURE
eyJhbGciOiJIUzUxMiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.jEXUnl65SWLJzeihkvoTkX_tuL8PCHQCZyRh1He99Aj-N8CdDFYTz-c72fMSHWpvZ8hj5NNaKOBLubNVd5Ad2A
OK
"####,
    );
}

/// RS256, ES256 and EdDSA tokens signed with the `openssl` command line.
#[test]
fn tokens_from_openssl_verify() {
    check(
        "tokens_from_openssl_verify",
        r####"import "std:jwt"
import "std:crypto"
import "std:encoding"
import "std:json"
import "std:types"

fn key_of(source: Text) -> JwtKey:
    match json_parse(source):
        Ok(value):
            return unwrap(jwt_key_from_jwk(value))
        Err(problem):
            return jwt_hmac_key(bytes_from_text(""))

fn say(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK " + token.algorithm + " " + json_stringify(token.claims))
        Err(problem):
            print(problem.code)

fn code_of(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK")
        Err(problem):
            print(problem.code)

fn signed(result: Result[Text, StdError]) -> Unit:
    match result:
        Ok(token):
            print(token)
        Err(problem):
            print(problem.code)

fn secret() -> Bytes:
    return unwrap(hex_decode("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f"))

fn main() -> Int:
    let claims = unwrap(json_parse("{\"aud\":[\"api\",\"web\"],\"exp\":1700003600,\"iat\":1700000000,\"iss\":\"https://issuer.example\",\"name\":\"Ada Lovelace é\",\"nbf\":1700000000,\"sub\":\"ada\"}"))
    let rsa = jwt_rsa_key(unwrap(hex_decode("b3eb380cd244fc1d72a253bf9b94ead284d7a2431feea7755fb1bc428ea9b60daa4545001301c29905c38317e92c310ac1ad08e2d75609b4ead213be5b0682e2780146b430b7941a76e34fd80179d95d45e9894d8e2ee2f99025f23c8499f29da8d6e27f499b34ca09109cfbb27b607d73e162386cb5c57130fcb368c85f44bbd5f33cf67a892feeb61902c3b8776880025f56ec51078228327b26b5368da47e1d644d699299c6301df157f7207f6880abd15fd6b36da97386c7ef2388698ffa45d2b883c9c95c94e64503dc7b2c6751ddde12d2fdf312834f9c9c48a5d9bebf788dbd9f495c45344341950bde1506959aa962c940974ddbeec3b3567f2ef369")), unwrap(hex_decode("010001")))
    let ec = jwt_es256_key(unwrap(hex_decode("04ffad78fdc7a74c74340b60f843cb2d78884129155220a3ba857459ba4a6ba3156401bc3d9051385cbcade6d4e3d09df9d781de424bc806cd5950ba4e5e6bebb9")))
    let public_key = jwt_ed25519_public_key(unwrap(hex_decode("eff3bd305fa019c8770749254dc1cd510962a4a1dd27c694b8c2b59a005d285f")))
    let private_key = jwt_ed25519_private_key(unwrap(hex_decode("10cffeba92702cdad500335798a45ba72c7acf26993f6440351f16eb652976ad")))
    say(jwt_verify("eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.NFDNjY3_ROyMhicWEFYI2fygP6Hxm-UbUnv5hnQL2wFiWceRkb5TG5zE2GOJRoaFsg0NMcxnaLwlHqzj9qEPtOvXhLKO5FyzgYPfp8WztJ9zpoHmgMD2PrqeWMEGeG3PKfnEYYhRgekWNufCSHiqaJVnlfMmKUkz6KV4PJbtHTSVMIEq8JJAnBLaotE9JdJpfTkiZNl6snfPXwCXm6SqFvl0JQsszSU5NJhi7_aDopZDbwW0DHTGp0azx0B1fg-eeriBih1Sqo0p0zgQ3vbMTtBC2PfGeLrIw0bh3TUTCiFNPwOknxYXgr2HmnxWiBEEK2Bt3QOvWvGKTfqi5Cfu1w", ["RS256"], rsa, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJAdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.NFDNjY3_ROyMhicWEFYI2fygP6Hxm-UbUnv5hnQL2wFiWceRkb5TG5zE2GOJRoaFsg0NMcxnaLwlHqzj9qEPtOvXhLKO5FyzgYPfp8WztJ9zpoHmgMD2PrqeWMEGeG3PKfnEYYhRgekWNufCSHiqaJVnlfMmKUkz6KV4PJbtHTSVMIEq8JJAnBLaotE9JdJpfTkiZNl6snfPXwCXm6SqFvl0JQsszSU5NJhi7_aDopZDbwW0DHTGp0azx0B1fg-eeriBih1Sqo0p0zgQ3vbMTtBC2PfGeLrIw0bh3TUTCiFNPwOknxYXgr2HmnxWiBEEK2Bt3QOvWvGKTfqi5Cfu1w", ["RS256"], rsa, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.NFDAjY3_ROyMhicWEFYI2fygP6Hxm-UbUnv5hnQL2wFiWceRkb5TG5zE2GOJRoaFsg0NMcxnaLwlHqzj9qEPtOvXhLKO5FyzgYPfp8WztJ9zpoHmgMD2PrqeWMEGeG3PKfnEYYhRgekWNufCSHiqaJVnlfMmKUkz6KV4PJbtHTSVMIEq8JJAnBLaotE9JdJpfTkiZNl6snfPXwCXm6SqFvl0JQsszSU5NJhi7_aDopZDbwW0DHTGp0azx0B1fg-eeriBih1Sqo0p0zgQ3vbMTtBC2PfGeLrIw0bh3TUTCiFNPwOknxYXgr2HmnxWiBEEK2Bt3QOvWvGKTfqi5Cfu1w", ["RS256"], rsa, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    say(jwt_verify("eyJhbGciOiJFUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.Ic48RKkmKEixT0F4r0Dnm1LGoy3SOglEmVzQGa7OAR8Xxx4YoDUXHfkwM3vH7oJk7QwR-meEZOAKsq4Rwf2eBw", ["ES256"], ec, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJFUzI1NiIsInR5cCI6IkpXVCJ9.eyJAdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.Ic48RKkmKEixT0F4r0Dnm1LGoy3SOglEmVzQGa7OAR8Xxx4YoDUXHfkwM3vH7oJk7QwR-meEZOAKsq4Rwf2eBw", ["ES256"], ec, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJFUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.Ic4ARKkmKEixT0F4r0Dnm1LGoy3SOglEmVzQGa7OAR8Xxx4YoDUXHfkwM3vH7oJk7QwR-meEZOAKsq4Rwf2eBw", ["ES256"], ec, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    say(jwt_verify("eyJhbGciOiJFZERTQSIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.VXsfX2Tg9q_1EQGb2lhlfU2_poVPQ-iZu8zouJmsPut-TdvCT-2Uk30_L4L46Z1suERGbaf_NSvcUgwoasCAAg", ["EdDSA"], public_key, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJFZERTQSIsInR5cCI6IkpXVCJ9.eyJAdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.VXsfX2Tg9q_1EQGb2lhlfU2_poVPQ-iZu8zouJmsPut-TdvCT-2Uk30_L4L46Z1suERGbaf_NSvcUgwoasCAAg", ["EdDSA"], public_key, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJFZERTQSIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.VXsAX2Tg9q_1EQGb2lhlfU2_poVPQ-iZu8zouJmsPut-TdvCT-2Uk30_L4L46Z1suERGbaf_NSvcUgwoasCAAg", ["EdDSA"], public_key, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJFZERTQSIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.VXsfX2Tg9q_1EQGb2lhlfU2_poVPQ-iZu8zouJmsPut-TdvCT-2Uk30_L4L46Z1suERGbaf_NSvcUgwoasCAAg", ["EdDSA"], private_key, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    signed(jwt_sign(claims, "EdDSA", private_key))
    signed(jwt_sign(claims, "EdDSA", public_key))
    signed(jwt_sign(claims, "RS256", rsa))
    signed(jwt_sign(claims, "ES256", ec))
    return 0
"####,
        r####"OK RS256 {"aud":["api","web"],"exp":1700003600,"iat":1700000000,"iss":"https://issuer.example","name":"Ada Lovelace é","nbf":1700000000,"sub":"ada"}
E_JWT_SIGNATURE
E_JWT_SIGNATURE
OK ES256 {"aud":["api","web"],"exp":1700003600,"iat":1700000000,"iss":"https://issuer.example","name":"Ada Lovelace é","nbf":1700000000,"sub":"ada"}
E_JWT_SIGNATURE
E_JWT_SIGNATURE
OK EdDSA {"aud":["api","web"],"exp":1700003600,"iat":1700000000,"iss":"https://issuer.example","name":"Ada Lovelace é","nbf":1700000000,"sub":"ada"}
E_JWT_SIGNATURE
E_JWT_SIGNATURE
OK
eyJhbGciOiJFZERTQSIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.VXsfX2Tg9q_1EQGb2lhlfU2_poVPQ-iZu8zouJmsPut-TdvCT-2Uk30_L4L46Z1suERGbaf_NSvcUgwoasCAAg
E_JWT_KEY
E_JWT_ALG
E_JWT_ALG
"####,
    );
}

/// `none`, algorithms outside the list and keys of the wrong kind are refused.
#[test]
fn the_caller_chooses_the_algorithms_and_the_key_fits_them() {
    check(
        "the_caller_chooses_the_algorithms_and_the_key_fits_them",
        r####"import "std:jwt"
import "std:crypto"
import "std:encoding"
import "std:json"
import "std:types"

fn key_of(source: Text) -> JwtKey:
    match json_parse(source):
        Ok(value):
            return unwrap(jwt_key_from_jwk(value))
        Err(problem):
            return jwt_hmac_key(bytes_from_text(""))

fn say(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK " + token.algorithm + " " + json_stringify(token.claims))
        Err(problem):
            print(problem.code)

fn code_of(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK")
        Err(problem):
            print(problem.code)

fn signed(result: Result[Text, StdError]) -> Unit:
    match result:
        Ok(token):
            print(token)
        Err(problem):
            print(problem.code)

fn secret() -> Bytes:
    return unwrap(hex_decode("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f"))

fn main() -> Int:
    let shared = jwt_hmac_key(secret())
    let rsa = jwt_rsa_key(unwrap(hex_decode("b3eb380cd244fc1d72a253bf9b94ead284d7a2431feea7755fb1bc428ea9b60daa4545001301c29905c38317e92c310ac1ad08e2d75609b4ead213be5b0682e2780146b430b7941a76e34fd80179d95d45e9894d8e2ee2f99025f23c8499f29da8d6e27f499b34ca09109cfbb27b607d73e162386cb5c57130fcb368c85f44bbd5f33cf67a892feeb61902c3b8776880025f56ec51078228327b26b5368da47e1d644d699299c6301df157f7207f6880abd15fd6b36da97386c7ef2388698ffa45d2b883c9c95c94e64503dc7b2c6751ddde12d2fdf312834f9c9c48a5d9bebf788dbd9f495c45344341950bde1506959aa962c940974ddbeec3b3567f2ef369")), unwrap(hex_decode("010001")))
    code_of(jwt_verify("eyJhbGciOiJub25lIn0.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.", ["none"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJub25lIn0.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.zUGjL2U0z72CHrCexy3eXHQqPOGZOgrXiW-J4RnJKw8", ["HS384", "HS512"], shared, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.zUGjL2U0z72CHrCexy3eXHQqPOGZOgrXiW-J4RnJKw8", [], shared, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.zUGjL2U0z72CHrCexy3eXHQqPOGZOgrXiW-J4RnJKw8", ["HS256", "RS256"], rsa, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.NFDNjY3_ROyMhicWEFYI2fygP6Hxm-UbUnv5hnQL2wFiWceRkb5TG5zE2GOJRoaFsg0NMcxnaLwlHqzj9qEPtOvXhLKO5FyzgYPfp8WztJ9zpoHmgMD2PrqeWMEGeG3PKfnEYYhRgekWNufCSHiqaJVnlfMmKUkz6KV4PJbtHTSVMIEq8JJAnBLaotE9JdJpfTkiZNl6snfPXwCXm6SqFvl0JQsszSU5NJhi7_aDopZDbwW0DHTGp0azx0B1fg-eeriBih1Sqo0p0zgQ3vbMTtBC2PfGeLrIw0bh3TUTCiFNPwOknxYXgr2HmnxWiBEEK2Bt3QOvWvGKTfqi5Cfu1w", ["HS256", "RS256"], shared, jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOlsiYXBpIiwid2ViIl0sImV4cCI6MTcwMDAwMzYwMCwiaWF0IjoxNzAwMDAwMDAwLCJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwibmFtZSI6IkFkYSBMb3ZlbGFjZSDDqSIsIm5iZiI6MTcwMDAwMDAwMCwic3ViIjoiYWRhIn0.zUGjL2U0z72CHrCexy3eXHQqPOGZOgrXiW-J4RnJKw8", ["HS256"], jwt_hmac_key(bytes_from_text("short")), jwt_checks(1700000100, issuer="https://issuer.example", audience="web")))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiIsImNyaXQiOlsieCJdLCJ4IjoxfQ.e30.gBUhjpeaW78OUE1hicQnmroyUBlXvbE5HoZYovYpGFA", ["HS256"], shared, jwt_checks(0, require_expiry=false)))
    signed(jwt_sign(json_object(), "none", shared))
    signed(jwt_sign(json_object(), "HS256", jwt_hmac_key(bytes_from_text("short"))))
    signed(jwt_sign(json_array(), "HS256", shared))
    signed(jwt_sign(json_object(), "HS256", shared, header={"alg": "none"}))
    let token = unwrap(jwt_sign(json_object(), "HS256", shared, header={"kid": "k1"}))
    print(json_stringify(unwrap(jwt_header(token))))
    return 0
"####,
        r####"E_JWT_ALG
E_JWT_ALG
E_JWT_ALG
E_JWT_ALG
E_JWT_KEY
E_JWT_KEY
E_JWT_KEY
E_JWT_CRIT
E_JWT_ALG
E_JWT_KEY
E_JWT_MALFORMED
E_JWT_ALG
{"alg":"HS256","kid":"k1","typ":"JWT"}
"####,
    );
}

/// `exp`, `nbf`, `iat`, `iss` and `aud` against the time and names the caller passes in.
#[test]
fn claims_are_held_to_the_checks() {
    check(
        "claims_are_held_to_the_checks",
        r####"import "std:jwt"
import "std:crypto"
import "std:encoding"
import "std:json"
import "std:types"

fn key_of(source: Text) -> JwtKey:
    match json_parse(source):
        Ok(value):
            return unwrap(jwt_key_from_jwk(value))
        Err(problem):
            return jwt_hmac_key(bytes_from_text(""))

fn say(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK " + token.algorithm + " " + json_stringify(token.claims))
        Err(problem):
            print(problem.code)

fn code_of(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK")
        Err(problem):
            print(problem.code)

fn signed(result: Result[Text, StdError]) -> Unit:
    match result:
        Ok(token):
            print(token)
        Err(problem):
            print(problem.code)

fn secret() -> Bytes:
    return unwrap(hex_decode("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f"))

fn main() -> Int:
    let shared = jwt_hmac_key(secret())
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMH0.gCRmcvn9DYisINK2Loh_OIp86nzLsbLS5X2Ly0c5auw", ["HS256"], shared, jwt_checks(99)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMH0.gCRmcvn9DYisINK2Loh_OIp86nzLsbLS5X2Ly0c5auw", ["HS256"], shared, jwt_checks(100)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMC41fQ.j9lHQwisw7By94DEE2IwOFyVbqEFflxWAO0Ktd_O6g4", ["HS256"], shared, jwt_checks(100)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.e30.xp_t_ZfZxXujYufzsLkSNkLra22XJjJanvaDCnSDu60", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.e30.xp_t_ZfZxXujYufzsLkSNkLra22XJjJanvaDCnSDu60", ["HS256"], shared, jwt_checks(0, require_expiry=false)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOiIxMDAifQ.94H3MvhGp9V2pvrZAtBRjvS6_wZsNkJlRHOcCF-LZLM", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMCwibmJmIjo1MH0.EzlYMXuxOOGAj6K40b0viob6wbLb-p7Bd6Ri2OIlvrM", ["HS256"], shared, jwt_checks(49)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMCwibmJmIjo1MH0.EzlYMXuxOOGAj6K40b0viob6wbLb-p7Bd6Ri2OIlvrM", ["HS256"], shared, jwt_checks(49, leeway=1)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMCwiaWF0Ijo1MH0.VsMK4ONq8tBHskBXSkVmbjCH_YpoIoV3Hxbo1uXvOek", ["HS256"], shared, jwt_checks(10)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMCwiaXNzIjoiYSJ9.yDeXg6Tb_DQgVmnHCF5LtyrcY4yN_Zv1k_2FwFJCd1g", ["HS256"], shared, jwt_checks(0, issuer="b")))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMH0.gCRmcvn9DYisINK2Loh_OIp86nzLsbLS5X2Ly0c5auw", ["HS256"], shared, jwt_checks(0, issuer="b")))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMCwiaXNzIjo1fQ.a1ehWmy-__1a9iKMSH-fThpxlkKS_AV5cAu22GfMGXo", ["HS256"], shared, jwt_checks(0, issuer="b")))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMCwiYXVkIjoiYSJ9.mPmmslMpB-U-4EYlN6iTV7ixdjOgxUe_sa0Wi_hDibA", ["HS256"], shared, jwt_checks(0, audience="a")))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMCwiYXVkIjoiYSJ9.mPmmslMpB-U-4EYlN6iTV7ixdjOgxUe_sa0Wi_hDibA", ["HS256"], shared, jwt_checks(0, audience="b")))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMCwiYXVkIjpbImEiLCJiIl19.tvXI-jvdnGhp1OglKo0EUwW0NvGcnHsumGMARtDKwPM", ["HS256"], shared, jwt_checks(0, audience="c")))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMCwiYXVkIjoiYSJ9.mPmmslMpB-U-4EYlN6iTV7ixdjOgxUe_sa0Wi_hDibA", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMH0.gCRmcvn9DYisINK2Loh_OIp86nzLsbLS5X2Ly0c5auw", ["HS256"], shared, jwt_checks(0, audience="a")))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMCwiYXVkIjpbMV19.TUEPaHFIdOR5d9LaPrlNWdJRDVZT0tVX1UxWwVYEtLc", ["HS256"], shared, jwt_checks(0, audience="a")))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMCwiYXVkIjo3fQ.rkNjz_cjn5gTiZffGBsaprufYMSEbti-b982J6Ow70A", ["HS256"], shared, jwt_checks(0, audience="a")))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.WzFd.AwtLRqdtaTQHD3rKOB2IKp3OOYTm7MShdgBC8ceg-J8", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMCwiZXhwIjo5MDB9.V2gFOZt5s8fqKR7iZmNunUE0XfL0vYjkwnbvomxsyBM", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.bm90IGpzb24._APg5z2OxTUhqC-l_tECLD8hM41JaXOcxS6zWEgwuro", ["HS256"], shared, jwt_checks(0)))
    return 0
"####,
        r####"OK
E_JWT_EXPIRED
OK
E_JWT_EXPIRED
OK
E_JWT_CLAIM
E_JWT_NOT_YET
OK
E_JWT_NOT_YET
E_JWT_ISSUER
E_JWT_ISSUER
E_JWT_CLAIM
OK
E_JWT_AUDIENCE
E_JWT_AUDIENCE
E_JWT_AUDIENCE
E_JWT_AUDIENCE
E_JWT_CLAIM
E_JWT_CLAIM
E_JWT_MALFORMED
E_JWT_MALFORMED
E_JWT_MALFORMED
"####,
    );
}

/// Wrong shapes, padding, the standard alphabet and headers that are not objects with a text `alg`.
#[test]
fn malformed_tokens_are_refused() {
    check(
        "malformed_tokens_are_refused",
        r####"import "std:jwt"
import "std:crypto"
import "std:encoding"
import "std:json"
import "std:types"

fn key_of(source: Text) -> JwtKey:
    match json_parse(source):
        Ok(value):
            return unwrap(jwt_key_from_jwk(value))
        Err(problem):
            return jwt_hmac_key(bytes_from_text(""))

fn say(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK " + token.algorithm + " " + json_stringify(token.claims))
        Err(problem):
            print(problem.code)

fn code_of(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK")
        Err(problem):
            print(problem.code)

fn signed(result: Result[Text, StdError]) -> Unit:
    match result:
        Ok(token):
            print(token)
        Err(problem):
            print(problem.code)

fn secret() -> Bytes:
    return unwrap(hex_decode("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f"))

fn main() -> Int:
    let shared = jwt_hmac_key(secret())
    code_of(jwt_verify("", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("abc", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMH0", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMH0.gCRmcvn9DYisINK2Loh_OIp86nzLsbLS5X2Ly0c5auw.x", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMH0.gCRmcvn9DYisINK2Loh_OIp86nzLsbLS5X2Ly0c5auw=", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMH0=.gCRmcvn9DYisINK2Loh_OIp86nzLsbLS5X2Ly0c5auw", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMH0.gCRmcvn9DYisINK2Loh_OIp86nzLsbLS5X2Ly0c5au+", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("!!!.eyJleHAiOjEwMH0.gCRmcvn9DYisINK2Loh_OIp86nzLsbLS5X2Ly0c5auw", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("W10.e30.nEEoGVPPF2Ky7Z6b1YsCSzFQoEzI6ACXT-G_A5S0KW0", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJ0eXAiOiJKV1QifQ.e30.lrtWlEUQeg8R0ScM28Pr71FsAk6mvdYyM3mxqPifHkI", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOjV9.e30.QYcS5Qn--cTbwJe98NlxJ4yPYZf79Aoz5PiJA8_hkfU", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiIsImFsZyI6Im5vbmUifQ.e30.xO62pcwMj60JvTR644h3g4HEPTDLhAgbscQXmTUbcTM", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiI.e30.faflCVxpj0_zVBM3ZVaUgTVOnaqW1jiwfcBnaWqdONg", ["HS256"], shared, jwt_checks(0)))
    code_of(jwt_verify("eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjEwMH0.", ["HS256"], shared, jwt_checks(0)))
    return 0
"####,
        r####"E_JWT_MALFORMED
E_JWT_MALFORMED
E_JWT_MALFORMED
E_JWT_MALFORMED
E_JWT_MALFORMED
E_JWT_MALFORMED
E_JWT_MALFORMED
E_JWT_MALFORMED
E_JWT_MALFORMED
E_JWT_MALFORMED
E_JWT_MALFORMED
E_JWT_MALFORMED
E_JWT_MALFORMED
E_JWT_SIGNATURE
"####,
    );
}

/// Against `hashlib` and `hmac`, across the block and padding boundaries.
#[test]
fn sha384_and_the_longer_hmac_agree_with_python() {
    check(
        "sha384_and_the_longer_hmac_agree_with_python",
        r####"import "std:jwt"
import "std:crypto"
import "std:encoding"
import "std:json"
import "std:types"

fn key_of(source: Text) -> JwtKey:
    match json_parse(source):
        Ok(value):
            return unwrap(jwt_key_from_jwk(value))
        Err(problem):
            return jwt_hmac_key(bytes_from_text(""))

fn say(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK " + token.algorithm + " " + json_stringify(token.claims))
        Err(problem):
            print(problem.code)

fn code_of(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK")
        Err(problem):
            print(problem.code)

fn signed(result: Result[Text, StdError]) -> Unit:
    match result:
        Ok(token):
            print(token)
        Err(problem):
            print(problem.code)

fn secret() -> Bytes:
    return unwrap(hex_decode("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f"))

fn main() -> Int:
    var data0: List[Int] = []
    for i in range(0):
        set data0 = list_push(data0, i % 251)
    print(hex_encode(crypto_sha384(bytes_from_ints(data0))))
    var data1: List[Int] = []
    for i in range(1):
        set data1 = list_push(data1, i % 251)
    print(hex_encode(crypto_sha384(bytes_from_ints(data1))))
    var data111: List[Int] = []
    for i in range(111):
        set data111 = list_push(data111, i % 251)
    print(hex_encode(crypto_sha384(bytes_from_ints(data111))))
    var data112: List[Int] = []
    for i in range(112):
        set data112 = list_push(data112, i % 251)
    print(hex_encode(crypto_sha384(bytes_from_ints(data112))))
    var data127: List[Int] = []
    for i in range(127):
        set data127 = list_push(data127, i % 251)
    print(hex_encode(crypto_sha384(bytes_from_ints(data127))))
    var data128: List[Int] = []
    for i in range(128):
        set data128 = list_push(data128, i % 251)
    print(hex_encode(crypto_sha384(bytes_from_ints(data128))))
    var data129: List[Int] = []
    for i in range(129):
        set data129 = list_push(data129, i % 251)
    print(hex_encode(crypto_sha384(bytes_from_ints(data129))))
    var data300: List[Int] = []
    for i in range(300):
        set data300 = list_push(data300, i % 251)
    print(hex_encode(crypto_sha384(bytes_from_ints(data300))))
    var long: List[Int] = []
    for n in range(200):
        set long = list_push(long, n)
    print(hex_encode(crypto_hmac_sha512(bytes_from_ints(long), bytes_from_text("abc"))))
    return 0
"####,
        r####"38b060a751ac96384cd9327eb1b1e36a21fdb71114be07434c0cc7bf63f6e1da274edebfe76f65fbd51ad2f14898b95b
bec021b4f368e3069134e012c2b4307083d3a9bdd206e24e5f0d86e13d6636655933ec2b413465966817a9c208a11717
f5f9fe110d809d34029de262a01b208356caec6e054c7f926b2591f6c9780579d4b59f5578c6f531a84f158a33660cef
33ba080ec0ccb378e4e95fed3b26c23aa1a280476e007519ee47f60cd9c5c8a65d627259a9aa2fd33ca06d3c14ee5548
d5fcfe2fcf6b3ef375ede37c8123d9b78065fecc1d55197e2f7721e6e9a93d0ba4d7fd15f9b96dea2744df24141ba2ef
ca2385773319124534111a36d0581fc3f00815e907034b90cff9c3a861e126a741d5dfcff65a417b6d7296863ac0ec17
ef49ae5b9ad51433d00323528d81ea8d2e4d2b507dbd9f1cb84f952b66249a788b1c89fcdb77a0db9f1feb901d47fc73
81f37398a358948c72eae8400060522a95f3b6a1bb8607270f64087346d7644f1ba945c6bd2976f1cb5d8eb7a5469b10
4319a6f0a1f256bd58e92f10f14b80a68042694625f8afdceff857a255d5756160447262314594a30f122eb81428c55c1da267dadcaa0c6f9c8e3daf17bb19e7
"####,
    );
}

/// RFC 4648 section 10 vectors without padding, and what the decoder refuses.
#[test]
fn unpadded_base64url_is_strict() {
    check(
        "unpadded_base64url_is_strict",
        r####"import "std:jwt"
import "std:crypto"
import "std:encoding"
import "std:json"
import "std:types"

fn key_of(source: Text) -> JwtKey:
    match json_parse(source):
        Ok(value):
            return unwrap(jwt_key_from_jwk(value))
        Err(problem):
            return jwt_hmac_key(bytes_from_text(""))

fn say(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK " + token.algorithm + " " + json_stringify(token.claims))
        Err(problem):
            print(problem.code)

fn code_of(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK")
        Err(problem):
            print(problem.code)

fn signed(result: Result[Text, StdError]) -> Unit:
    match result:
        Ok(token):
            print(token)
        Err(problem):
            print(problem.code)

fn secret() -> Bytes:
    return unwrap(hex_decode("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f"))

fn main() -> Int:
    for text in ["", "f", "fo", "foo", "foob", "fooba", "foobar"]:
        let coded = base64url_encode_unpadded(bytes_from_text(text))
        print(coded + " " + unwrap(encoding_utf8_decode(unwrap(base64url_decode_unpadded(coded)))))
    print(base64url_encode_unpadded(bytes_from_ints([251, 239, 255])))
    for bad in ["Zg==", "Zg=", "+/8", "Z", "Zh", "Zm9v\n", "Zm 9v", "Zm9vY"]:
        match base64url_decode_unpadded(bad):
            Ok(data):
                print("accepted " + bad)
            Err(problem):
                print(problem.code)
    return 0
"####,
        r####" 
Zg f
Zm8 fo
Zm9v foo
Zm9vYg foob
Zm9vYmE fooba
Zm9vYmFy foobar
--__
E_BASE64_INVALID
E_BASE64_INVALID
E_BASE64_INVALID
E_BASE64_INVALID
E_BASE64_INVALID
E_BASE64_INVALID
E_BASE64_INVALID
E_BASE64_INVALID
"####,
    );
}
