use ring::{aead, digest, hmac, pbkdf2, signature};
use ring::signature::KeyPair;

fn main() {
    let data: Vec<u8> = (0..10_000u32).map(|i| i as u8).collect();
    for algorithm in [&digest::SHA256, &digest::SHA384, &digest::SHA512] {
        println!("{:?}", digest::digest(algorithm, &data));
    }
    let key = hmac::Key::new(hmac::HMAC_SHA256, b"key");
    println!("{:?}", hmac::sign(&key, &data).as_ref());
    let mut out = [0u8; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, 100.try_into().unwrap(), b"salt", b"secret", &mut out);
    println!("{out:?}");
    for algorithm in [&aead::AES_256_GCM, &aead::CHACHA20_POLY1305] {
        let key = aead::LessSafeKey::new(aead::UnboundKey::new(algorithm, &[7; 32]).unwrap());
        let mut sealed = data[..100].to_vec();
        let nonce = aead::Nonce::assume_unique_for_key([1; 12]);
        key.seal_in_place_append_tag(nonce, aead::Aad::empty(), &mut sealed).unwrap();
        println!("{sealed:?}");
    }
    let pair = signature::Ed25519KeyPair::from_seed_unchecked(&[5; 32]).unwrap();
    let signed = pair.sign(&data);
    let public = signature::UnparsedPublicKey::new(&signature::ED25519, pair.public_key().as_ref());
    println!("{:?} {}", signed.as_ref(), public.verify(&data, signed.as_ref()).is_ok());
}
