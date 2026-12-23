using BenchmarkDotNet.Attributes;

namespace Dapper.Tests.Performance
{
    public class SomaBenchmarks : BenchmarkBase
    {
        private dynamic _sdb;

        [GlobalSetup]
        public void Setup()
        {
            BaseSetup();
            _sdb = Simple.Data.Database.OpenConnection(ConnectionString);
        }

<<<<<<< ours (method QueryDynamic())
        [Benchmark(Description = "FindById (dynamic)", OperationsPerInvoke = Iterations)]
||||||| base
        [Benchmark(Description = "FindById", OperationsPerInvoke = Iterations)]
=======
        [Benchmark(Description = "FindById")]
>>>>>>> theirs
        public dynamic QueryDynamic()
        {
            Step();
            return _sdb.Posts.FindById(i).FirstOrDefault();
        }
    }
}