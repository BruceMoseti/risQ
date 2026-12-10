#include <leveldb/db.h>
#include <leveldb/filter_policy.h>
#include <leveldb/write_batch.h>

#include <algorithm>
#include <bit>
#include <chrono>
#include <cstdint>
#include <filesystem>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>

std::string key(unsigned n) {
    std::string bytes(4, '\0');
    bytes[2] = static_cast<char>(n >> 8);
    bytes[3] = static_cast<char>(n);
    return bytes;
}

int main(int argc, char** argv) {
    try {
        if (argc != 2 || !std::filesystem::is_empty(argv[1]))
            throw std::runtime_error("pass an empty scratch directory");
        auto check = [](const leveldb::Status& status) {
            if (!status.ok()) throw std::runtime_error(status.ToString());
        };
        std::unique_ptr<const leveldb::FilterPolicy> filter(leveldb::NewBloomFilterPolicy(8));
        leveldb::Options settings;
        settings.create_if_missing = true;
        settings.error_if_exists = true;
        settings.compression = leveldb::kNoCompression;
        settings.filter_policy = filter.get();
        leveldb::DB* raw = nullptr;
        check(leveldb::DB::Open(settings, argv[1], &raw));
        std::unique_ptr<leveldb::DB> store(raw);
        leveldb::WriteOptions write;
        write.sync = true;
        for (unsigned j = 0; j < 512; ++j) {
            leveldb::WriteBatch batch;
            std::string value(64, '\0');
            for (unsigned i = 0; i < 64; i += 8) {
                value[i] = static_cast<char>(j + 1);
                value[i+1] = static_cast<char>((j + 1) >> 8);
            }
            for (unsigned i = 0; i < 4; ++i)
                batch.Put(key((j * 751 + i * 61) % 512), value);
            check(store->Write(write, &batch));
        }
        store->CompactRange(nullptr, nullptr);
        using Clock = std::chrono::steady_clock;
        std::uint64_t checksum = 0;
        std::vector<std::uint64_t> times;
        for (unsigned j = 0; j < 8192; ++j) {
            const auto query = key((j * 877) % 768);
            std::string value;
            auto start = Clock::now();
            auto status = store->Get(leveldb::ReadOptions{}, query, &value);
            times.push_back(std::chrono::duration_cast<std::chrono::nanoseconds>(Clock::now() - start).count());
            if (!status.IsNotFound()) check(status);
            std::uint64_t n = 0;
            if (status.ok()) {
                if (value.size() != 64) throw std::runtime_error("unexpected value length");
                n = static_cast<unsigned char>(value[0]) | (static_cast<unsigned char>(value[1]) << 8);
            }
            checksum = std::rotl(checksum, 1) ^ n;
        }
        std::sort(times.begin(), times.end());
        std::cout << "{\"engine\":\"LevelDB " << leveldb::kMajorVersion << "." << leveldb::kMinorVersion
                  << "\",\"compression\":false,\"sync_batches\":true,\"compacted\":true,"
                     "\"committed_batches\":512,\"queries\":8192,\"p50_read_ns\":" << times[times.size()/2]
                  << ",\"p99_read_ns\":" << times[times.size()*99/100] << ",\"read_checksum_hex\":\""
                  << std::hex << checksum << "\"}\n";
    } catch (const std::exception& error) {
        std::cerr << "leveldb trace: " << error.what() << '\n';
        return 2;
    }
}
